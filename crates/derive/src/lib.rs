use proc_macro::TokenStream;
use proc_macro2::{Delimiter, Group, Literal, Punct, Spacing, Span, TokenTree};
use quote::{quote, ToTokens, TokenStreamExt};
use syn::{parse::Parser, spanned::Spanned, Data, DeriveInput, Expr, Fields, Lit, PathArguments};

#[proc_macro_attribute]
pub fn error(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand(attr.into(), item.into())
        .unwrap_or_else(|err| err.to_compile_error())
        .into()
}

const MAX_HELPER_ARITY: usize = 3;
const MIN_HELPER_USES: usize = 2;
const HELPER_SIG_SLOTS: usize = 28; // (2 + 4 + 8) * 2

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FormatKind {
    Display,
    Debug,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HelperSig {
    arity: u8,
    debug_mask: u8,
    has_suffix: bool,
}

impl HelperSig {
    #[inline]
    fn slot(self) -> usize {
        let base = match self.arity {
            1 => 0,
            2 => 2,
            3 => 6,
            _ => unreachable!(),
        };
        (base + self.debug_mask as usize) * 2 + usize::from(self.has_suffix)
    }

    fn ident(self, span: Span) -> syn::Ident {
        let mut buf = [0u8; 16];
        let prefix = b"__baxe_fmt_";
        buf[..prefix.len()].copy_from_slice(prefix);
        let mut len = prefix.len();
        for i in 0..self.arity {
            buf[len] = if (self.debug_mask & (1 << i)) != 0 {
                b'q'
            } else {
                b'd'
            };
            len += 1;
        }
        if self.has_suffix {
            buf[len] = b's';
            len += 1;
        }
        let name = std::str::from_utf8(&buf[..len]).unwrap();
        syn::Ident::new(name, span)
    }

    #[inline]
    fn is_debug(self, idx: u8) -> bool {
        (self.debug_mask & (1 << idx)) != 0
    }
}

struct SimpleFormat {
    sig: HelperSig,
    raw: String,
    lits: [(usize, usize); MAX_HELPER_ARITY + 1],
    args: [usize; MAX_HELPER_ARITY],
}

enum PreparedMessage {
    LiteralOnly(String),
    Simple {
        format: SimpleFormat,
        fallback_expr: Expr,
    },
    Fallback(Option<Expr>),
}

struct PreparedVariant<'a> {
    ident: &'a syn::Ident,
    fields: &'a Fields,
    field_count: usize,
    named_bindings: Vec<&'a syn::Ident>,
    attrs: BaxeAttributes,
    message: PreparedMessage,
}

fn expand(
    attr: proc_macro2::TokenStream,
    item: proc_macro2::TokenStream,
) -> syn::Result<proc_macro2::TokenStream> {
    let mut log_message_with = None;
    let mut hide_message = false;

    syn::meta::parser(|meta| {
        if meta.path.is_ident("logMessageWith") {
            log_message_with = Some(meta.value()?.parse::<Expr>()?);
        } else if meta.path.is_ident("hideMessage") {
            hide_message = true;
        } else if meta.input.peek(syn::Token![=]) {
            // Preserve support for ignored, unknown options.
            let _ = meta.value()?.parse::<Expr>()?;
        }
        Ok(())
    })
    .parse2(attr)?;

    let input: DeriveInput = syn::parse2(item)?;

    for attr in &input.attrs {
        if attr.path().is_ident("baxe") {
            let err = syn::Error::new(
                attr.span(),
                "The #[baxe(...)] attribute is only allowed on enum variants, not on the enum itself.",
            );
            return Err(err);
        }
    }

    let enum_name = input.ident;
    let data = match input.data {
        Data::Enum(data) => data,
        _ => {
            return Err(syn::Error::new(
                enum_name.span(),
                "baxe::error can only be applied to enums",
            ))
        }
    };

    let count = data.variants.len();
    let mut prepared = Vec::with_capacity(count);
    let mut helper_counts = [0usize; HELPER_SIG_SLOTS];
    let mut helper_sigs: [Option<HelperSig>; HELPER_SIG_SLOTS] = [None; HELPER_SIG_SLOTS];
    let mut helper_order: Vec<usize> = Vec::new();
    let mut max_tuple_arity = 0usize;

    for variant in &data.variants {
        let (field_count, named_bindings) = match &variant.fields {
            Fields::Unit => (0, Vec::new()),
            Fields::Unnamed(fields) => {
                let n = fields.unnamed.len();
                max_tuple_arity = max_tuple_arity.max(n);
                (n, Vec::new())
            }
            Fields::Named(fields) => {
                let mut names = Vec::with_capacity(fields.named.len());
                for f in &fields.named {
                    names.push(f.ident.as_ref().unwrap());
                }
                (names.len(), names)
            }
        };

        let mut attrs = parse_baxe_attributes(variant)?;
        let message = prepare_message(attrs.message.take(), field_count);
        if let PreparedMessage::Simple { ref format, .. } = message {
            let slot = format.sig.slot();
            if helper_counts[slot] == 0 {
                helper_sigs[slot] = Some(format.sig);
                helper_order.push(slot);
            }
            helper_counts[slot] += 1;
        }

        prepared.push(PreparedVariant {
            ident: &variant.ident,
            fields: &variant.fields,
            field_count,
            named_bindings,
            attrs,
            message,
        });
    }

    let call_site = Span::call_site();
    let self_ident = syn::Ident::new("Self", call_site);
    let f_ident = syn::Ident::new("f", call_site);
    let write_ident = syn::Ident::new("write", call_site);
    let write_str_ident = syn::Ident::new("write_str", call_site);
    let none_ident = syn::Ident::new("None", call_site);

    let tuple_idents: Vec<syn::Ident> = (0..max_tuple_arity)
        .map(|i| syn::Ident::new(&format!("arg{i}"), call_site))
        .collect();

    let mut helper_idents: [Option<syn::Ident>; HELPER_SIG_SLOTS] = std::array::from_fn(|_| None);
    let mut helper_defs = proc_macro2::TokenStream::new();
    for &slot in &helper_order {
        if helper_counts[slot] >= MIN_HELPER_USES {
            let sig = helper_sigs[slot].unwrap();
            let ident = sig.ident(call_site);
            emit_helper_fn(sig, &ident, call_site, &mut helper_defs);
            helper_idents[slot] = Some(ident);
        }
    }

    let variants_tokens = VariantsTokens(&data.variants);
    let message_arms = MessageArmsTokens {
        variants: &prepared,
        tuple_idents: &tuple_idents,
        helper_idents: &helper_idents,
        self_ident: &self_ident,
        f_ident: &f_ident,
        write_ident: &write_ident,
        write_str_ident: &write_str_ident,
        none_ident: &none_ident,
    };
    let status_arms = MetadataArmsTokens {
        variants: &prepared,
        tuple_idents: &tuple_idents,
        self_ident: &self_ident,
        none_ident: &none_ident,
        field: MetadataField::Status,
    };
    let tag_arms = MetadataArmsTokens {
        variants: &prepared,
        tuple_idents: &tuple_idents,
        self_ident: &self_ident,
        none_ident: &none_ident,
        field: MetadataField::Tag,
    };
    let code_arms = MetadataArmsTokens {
        variants: &prepared,
        tuple_idents: &tuple_idents,
        self_ident: &self_ident,
        none_ident: &none_ident,
        field: MetadataField::Code,
    };

    let from_body = match (log_message_with, hide_message) {
        (Some(log_fn), true) => quote! {
            #log_fn!("{}", error);
            let status = error.to_status_code();
            let tag: String = error.to_error_tag().to_string();
            BaxeError::new(status, None, error.to_error_code(), tag)
        },
        (Some(log_fn), false) => quote! {
            let message = error.to_string();
            #log_fn!("{}", message);
            let status = error.to_status_code();
            let tag: String = error.to_error_tag().to_string();
            BaxeError::new(status, Some(message), error.to_error_code(), tag)
        },
        (None, true) => quote! {
            let status = error.to_status_code();
            let tag: String = error.to_error_tag().to_string();
            BaxeError::new(status, None, error.to_error_code(), tag)
        },
        (None, false) => quote! {
            let status = error.to_status_code();
            let tag: String = error.to_error_tag().to_string();
            BaxeError::new(status, Some(error.to_string()), error.to_error_code(), tag)
        },
    };

    let expanded = quote! {
        #[derive(Debug)]
        pub enum #enum_name {
            #variants_tokens
        }

        impl std::fmt::Display for #enum_name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                #helper_defs
                match self {
                    #message_arms
                }
            }
        }

        impl std::error::Error for #enum_name {}

        impl BackendError for #enum_name {
            fn to_status_code(&self) -> axum::http::StatusCode {
                match self {
                    #status_arms
                }
            }

            fn to_error_tag(&self) -> impl std::fmt::Display {
                match self {
                    #tag_arms
                }
            }

            fn to_error_code(&self) -> u16 {
                match self {
                    #code_arms
                }
            }
        }

        impl From<#enum_name> for BaxeError {
            fn from(error: #enum_name) -> Self {
                #from_body
            }
        }

        impl IntoResponse for #enum_name {
            fn into_response(self) -> axum::response::Response {
                <BaxeError as axum::response::IntoResponse>::into_response(BaxeError::from(self))
            }
        }
    };

    Ok(expanded)
}

struct VariantsTokens<'a>(&'a syn::punctuated::Punctuated<syn::Variant, syn::Token![,]>);

impl ToTokens for VariantsTokens<'_> {
    fn to_tokens(&self, tokens: &mut proc_macro2::TokenStream) {
        for v in self.0 {
            v.ident.to_tokens(tokens);
            match &v.fields {
                Fields::Unit => {}
                Fields::Unnamed(fields) => {
                    let mut inner = proc_macro2::TokenStream::new();
                    for (i, f) in fields.unnamed.iter().enumerate() {
                        if i > 0 {
                            inner.append(Punct::new(',', Spacing::Alone));
                        }
                        f.ty.to_tokens(&mut inner);
                    }
                    tokens.append(Group::new(Delimiter::Parenthesis, inner));
                }
                Fields::Named(fields) => {
                    let mut inner = proc_macro2::TokenStream::new();
                    for (i, f) in fields.named.iter().enumerate() {
                        if i > 0 {
                            inner.append(Punct::new(',', Spacing::Alone));
                        }
                        f.ident.to_tokens(&mut inner);
                        inner.append(Punct::new(':', Spacing::Alone));
                        f.ty.to_tokens(&mut inner);
                    }
                    tokens.append(Group::new(Delimiter::Brace, inner));
                }
            }
            tokens.append(Punct::new(',', Spacing::Alone));
        }
    }
}

struct MessageArmsTokens<'a> {
    variants: &'a [PreparedVariant<'a>],
    tuple_idents: &'a [syn::Ident],
    helper_idents: &'a [Option<syn::Ident>; HELPER_SIG_SLOTS],
    self_ident: &'a syn::Ident,
    f_ident: &'a syn::Ident,
    write_ident: &'a syn::Ident,
    write_str_ident: &'a syn::Ident,
    none_ident: &'a syn::Ident,
}

impl ToTokens for MessageArmsTokens<'_> {
    fn to_tokens(&self, tokens: &mut proc_macro2::TokenStream) {
        for variant in self.variants {
            match &variant.message {
                PreparedMessage::LiteralOnly(literal) => {
                    push_wildcard_pattern(self.self_ident, variant.ident, variant.fields, tokens);
                    push_fat_arrow(tokens);
                    self.f_ident.to_tokens(tokens);
                    tokens.append(Punct::new('.', Spacing::Alone));
                    self.write_str_ident.to_tokens(tokens);
                    let mut args = proc_macro2::TokenStream::new();
                    args.append(Literal::string(literal));
                    tokens.append(Group::new(Delimiter::Parenthesis, args));
                    tokens.append(Punct::new(',', Spacing::Alone));
                }
                PreparedMessage::Simple {
                    format,
                    fallback_expr,
                } => {
                    push_bound_pattern(
                        self.self_ident,
                        variant.ident,
                        variant.fields,
                        variant.field_count,
                        self.tuple_idents,
                        &variant.named_bindings,
                        tokens,
                    );
                    push_fat_arrow(tokens);
                    if let Some(helper_ident) = &self.helper_idents[format.sig.slot()] {
                        helper_ident.to_tokens(tokens);
                        let mut call_args = proc_macro2::TokenStream::new();
                        self.f_ident.to_tokens(&mut call_args);
                        let arity = format.sig.arity as usize;
                        for i in 0..arity {
                            let (start, end) = format.lits[i];
                            call_args.append(Punct::new(',', Spacing::Alone));
                            call_args.append(Literal::string(&format.raw[start..end]));
                            call_args.append(Punct::new(',', Spacing::Alone));
                            let arg_idx = format.args[i];
                            let binding = match variant.fields {
                                Fields::Unnamed(_) => &self.tuple_idents[arg_idx],
                                Fields::Named(_) => variant.named_bindings[arg_idx],
                                Fields::Unit => unreachable!(),
                            };
                            binding.to_tokens(&mut call_args);
                        }
                        if format.sig.has_suffix {
                            let (start, end) = format.lits[arity];
                            call_args.append(Punct::new(',', Spacing::Alone));
                            call_args.append(Literal::string(&format.raw[start..end]));
                        }
                        tokens.append(Group::new(Delimiter::Parenthesis, call_args));
                    } else {
                        push_write_call(
                            self.write_ident,
                            self.f_ident,
                            Some(fallback_expr),
                            self.none_ident,
                            variant.fields,
                            variant.field_count,
                            self.tuple_idents,
                            &variant.named_bindings,
                            tokens,
                        );
                    }
                    tokens.append(Punct::new(',', Spacing::Alone));
                }
                PreparedMessage::Fallback(expr) => {
                    push_bound_pattern(
                        self.self_ident,
                        variant.ident,
                        variant.fields,
                        variant.field_count,
                        self.tuple_idents,
                        &variant.named_bindings,
                        tokens,
                    );
                    push_fat_arrow(tokens);
                    push_write_call(
                        self.write_ident,
                        self.f_ident,
                        expr.as_ref(),
                        self.none_ident,
                        variant.fields,
                        variant.field_count,
                        self.tuple_idents,
                        &variant.named_bindings,
                        tokens,
                    );
                    tokens.append(Punct::new(',', Spacing::Alone));
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum MetadataField {
    Status,
    Tag,
    Code,
}

struct MetadataArmsTokens<'a> {
    variants: &'a [PreparedVariant<'a>],
    tuple_idents: &'a [syn::Ident],
    self_ident: &'a syn::Ident,
    none_ident: &'a syn::Ident,
    field: MetadataField,
}

impl ToTokens for MetadataArmsTokens<'_> {
    fn to_tokens(&self, tokens: &mut proc_macro2::TokenStream) {
        for variant in self.variants {
            let expr = match self.field {
                MetadataField::Status => variant.attrs.status.as_ref(),
                MetadataField::Tag => variant.attrs.tag.as_ref(),
                MetadataField::Code => variant.attrs.code.as_ref(),
            };
            let independent = match expr {
                Some(e) => expr_is_binding_independent(
                    e,
                    variant.fields,
                    variant.field_count,
                    self.tuple_idents,
                    &variant.named_bindings,
                ),
                None => true,
            };
            if independent {
                push_wildcard_pattern(self.self_ident, variant.ident, variant.fields, tokens);
            } else {
                push_bound_pattern(
                    self.self_ident,
                    variant.ident,
                    variant.fields,
                    variant.field_count,
                    self.tuple_idents,
                    &variant.named_bindings,
                    tokens,
                );
            }
            push_fat_arrow(tokens);
            match expr {
                Some(e) => e.to_tokens(tokens),
                None => self.none_ident.to_tokens(tokens),
            }
            tokens.append(Punct::new(',', Spacing::Alone));
        }
    }
}

#[inline]
fn push_fat_arrow(tokens: &mut proc_macro2::TokenStream) {
    tokens.append(Punct::new('=', Spacing::Joint));
    tokens.append(Punct::new('>', Spacing::Alone));
}

#[inline]
fn push_self_variant_path(
    self_ident: &syn::Ident,
    variant_ident: &syn::Ident,
    tokens: &mut proc_macro2::TokenStream,
) {
    self_ident.to_tokens(tokens);
    tokens.append(Punct::new(':', Spacing::Joint));
    tokens.append(Punct::new(':', Spacing::Alone));
    variant_ident.to_tokens(tokens);
}

fn push_wildcard_pattern(
    self_ident: &syn::Ident,
    variant_ident: &syn::Ident,
    fields: &Fields,
    tokens: &mut proc_macro2::TokenStream,
) {
    push_self_variant_path(self_ident, variant_ident, tokens);
    match fields {
        Fields::Unit => {}
        Fields::Unnamed(_) => {
            let mut dots = proc_macro2::TokenStream::new();
            dots.append(Punct::new('.', Spacing::Joint));
            dots.append(Punct::new('.', Spacing::Alone));
            tokens.append(Group::new(Delimiter::Parenthesis, dots));
        }
        Fields::Named(_) => {
            let mut dots = proc_macro2::TokenStream::new();
            dots.append(Punct::new('.', Spacing::Joint));
            dots.append(Punct::new('.', Spacing::Alone));
            tokens.append(Group::new(Delimiter::Brace, dots));
        }
    }
}

fn push_bound_pattern(
    self_ident: &syn::Ident,
    variant_ident: &syn::Ident,
    fields: &Fields,
    field_count: usize,
    tuple_idents: &[syn::Ident],
    named_bindings: &[&syn::Ident],
    tokens: &mut proc_macro2::TokenStream,
) {
    push_self_variant_path(self_ident, variant_ident, tokens);
    match fields {
        Fields::Unit => {}
        Fields::Unnamed(_) => {
            let mut inner = proc_macro2::TokenStream::new();
            for (i, ident) in tuple_idents[..field_count].iter().enumerate() {
                if i > 0 {
                    inner.append(Punct::new(',', Spacing::Alone));
                }
                ident.to_tokens(&mut inner);
            }
            tokens.append(Group::new(Delimiter::Parenthesis, inner));
        }
        Fields::Named(_) => {
            let mut inner = proc_macro2::TokenStream::new();
            for (i, ident) in named_bindings.iter().enumerate() {
                if i > 0 {
                    inner.append(Punct::new(',', Spacing::Alone));
                }
                ident.to_tokens(&mut inner);
            }
            tokens.append(Group::new(Delimiter::Brace, inner));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn push_write_call(
    write_ident: &syn::Ident,
    f_ident: &syn::Ident,
    expr: Option<&Expr>,
    none_ident: &syn::Ident,
    fields: &Fields,
    field_count: usize,
    tuple_idents: &[syn::Ident],
    named_bindings: &[&syn::Ident],
    tokens: &mut proc_macro2::TokenStream,
) {
    write_ident.to_tokens(tokens);
    tokens.append(Punct::new('!', Spacing::Alone));
    let mut args = proc_macro2::TokenStream::new();
    f_ident.to_tokens(&mut args);
    args.append(Punct::new(',', Spacing::Alone));
    match expr {
        Some(e) => e.to_tokens(&mut args),
        None => none_ident.to_tokens(&mut args),
    }
    match fields {
        Fields::Unit => {}
        Fields::Unnamed(_) => {
            for ident in &tuple_idents[..field_count] {
                args.append(Punct::new(',', Spacing::Alone));
                ident.to_tokens(&mut args);
            }
        }
        Fields::Named(_) => {
            for ident in named_bindings {
                args.append(Punct::new(',', Spacing::Alone));
                ident.to_tokens(&mut args);
            }
        }
    }
    tokens.append(TokenTree::Group(Group::new(Delimiter::Parenthesis, args)));
}

fn emit_helper_fn(
    sig: HelperSig,
    fn_ident: &syn::Ident,
    call_site: Span,
    out: &mut proc_macro2::TokenStream,
) {
    let mut params = proc_macro2::TokenStream::new();
    let mut fmt_str = String::new();

    params.extend(quote! { f: &mut std::fmt::Formatter<'_> });
    for i in 0..sig.arity {
        let s_ident = syn::Ident::new(&format!("s{i}"), call_site);
        let a_ident = syn::Ident::new(&format!("a{i}"), call_site);
        let trait_path = if sig.is_debug(i) {
            quote! { std::fmt::Debug }
        } else {
            quote! { std::fmt::Display }
        };
        params.extend(quote! { , #s_ident: &str, #a_ident: &dyn #trait_path });
        fmt_str.push_str(&format!("{{{s_ident}}}"));
        if sig.is_debug(i) {
            fmt_str.push_str(&format!("{{{a_ident}:?}}"));
        } else {
            fmt_str.push_str(&format!("{{{a_ident}}}"));
        }
    }
    if sig.has_suffix {
        let last_s = syn::Ident::new(&format!("s{}", sig.arity), call_site);
        params.extend(quote! { , #last_s: &str });
        fmt_str.push_str(&format!("{{{last_s}}}"));
    }

    out.extend(quote! {
        #[inline(never)]
        #[allow(clippy::too_many_arguments)]
        fn #fn_ident(#params) -> std::fmt::Result {
            write!(f, #fmt_str)
        }
    });
}

fn expr_is_binding_independent(
    expr: &Expr,
    fields: &Fields,
    field_count: usize,
    tuple_idents: &[syn::Ident],
    named_bindings: &[&syn::Ident],
) -> bool {
    match expr {
        Expr::Lit(_) => true,
        Expr::Path(expr_path) => {
            if expr_path.qself.is_some() {
                return false;
            }
            if expr_path
                .path
                .segments
                .iter()
                .any(|seg| !matches!(seg.arguments, PathArguments::None))
            {
                return false;
            }
            if expr_path.path.leading_colon.is_some() {
                return true;
            }
            match expr_path.path.segments.first() {
                Some(first) => match fields {
                    Fields::Unit => true,
                    Fields::Unnamed(_) => !tuple_idents[..field_count].contains(&first.ident),
                    Fields::Named(_) => !named_bindings.iter().any(|b| **b == first.ident),
                },
                None => false,
            }
        }
        Expr::Unary(unary) => expr_is_binding_independent(
            &unary.expr,
            fields,
            field_count,
            tuple_idents,
            named_bindings,
        ),
        Expr::Paren(paren) => expr_is_binding_independent(
            &paren.expr,
            fields,
            field_count,
            tuple_idents,
            named_bindings,
        ),
        Expr::Group(group) => expr_is_binding_independent(
            &group.expr,
            fields,
            field_count,
            tuple_idents,
            named_bindings,
        ),
        _ => false,
    }
}

fn prepare_message(message: Option<Expr>, arg_count: usize) -> PreparedMessage {
    let Some(expr) = message else {
        return PreparedMessage::Fallback(None);
    };
    let lit_str = match &expr {
        Expr::Lit(expr_lit) => match &expr_lit.lit {
            Lit::Str(s) => s,
            _ => return PreparedMessage::Fallback(Some(expr)),
        },
        _ => return PreparedMessage::Fallback(Some(expr)),
    };

    let raw = lit_str.value();
    if arg_count == 0 {
        if let Some(unescaped) = parse_literal_only_format(&raw) {
            return PreparedMessage::LiteralOnly(unescaped);
        }
        return PreparedMessage::Fallback(Some(expr));
    }

    if let Some(format) = parse_simple_format(raw, arg_count) {
        return PreparedMessage::Simple {
            format,
            fallback_expr: expr,
        };
    }

    PreparedMessage::Fallback(Some(expr))
}

fn parse_literal_only_format(fmt: &str) -> Option<String> {
    if !fmt.contains(['{', '}']) {
        return Some(fmt.to_owned());
    }
    let bytes = fmt.as_bytes();
    let mut out = String::with_capacity(fmt.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                    out.push('{');
                    i += 2;
                } else {
                    return None;
                }
            }
            b'}' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'}' {
                    out.push('}');
                    i += 2;
                } else {
                    return None;
                }
            }
            _ => {
                let next = fmt[i..]
                    .find(['{', '}'])
                    .map_or(bytes.len(), |offset| i + offset);
                out.push_str(&fmt[i..next]);
                i = next;
            }
        }
    }
    Some(out)
}

fn parse_simple_format(raw: String, arg_count: usize) -> Option<SimpleFormat> {
    if arg_count == 0 || arg_count > 64 {
        return None;
    }
    let bytes = raw.as_bytes();
    let mut lits = [(0usize, 0usize); MAX_HELPER_ARITY + 1];
    let mut args = [0usize; MAX_HELPER_ARITY];
    let mut debug_mask = 0u8;
    let mut arity = 0usize;
    let mut used_mask = 0u64;
    let mut next_implicit = 0usize;
    let mut seg_start = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                // Fall back to `write!` if escaped braces are mixed with placeholders.
                if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                    return None;
                }
                if arity >= MAX_HELPER_ARITY {
                    return None;
                }
                let start = i + 1;
                let rel_end = raw[start..].find('}')?;
                let end = start + rel_end;
                let spec = &raw[start..end];
                if spec.contains('{') {
                    return None;
                }

                let (idx, kind) = if spec.is_empty() {
                    let idx = next_implicit;
                    next_implicit += 1;
                    (idx, FormatKind::Display)
                } else if spec == ":?" {
                    let idx = next_implicit;
                    next_implicit += 1;
                    (idx, FormatKind::Debug)
                } else if let Some(prefix) = spec.strip_suffix(":?") {
                    if prefix.is_empty() || !prefix.bytes().all(|b| b.is_ascii_digit()) {
                        return None;
                    }
                    (prefix.parse::<usize>().ok()?, FormatKind::Debug)
                } else if spec.bytes().all(|b| b.is_ascii_digit()) {
                    (spec.parse::<usize>().ok()?, FormatKind::Display)
                } else {
                    return None;
                };

                if idx >= arg_count {
                    return None;
                }
                used_mask |= 1u64 << idx;
                lits[arity] = (seg_start, i);
                args[arity] = idx;
                if kind == FormatKind::Debug {
                    debug_mask |= 1u8 << arity;
                }
                arity += 1;
                i = end + 1;
                seg_start = i;
            }
            b'}' => return None,
            _ => {
                i = raw[i..]
                    .find(['{', '}'])
                    .map_or(bytes.len(), |offset| i + offset);
            }
        }
    }

    if arity == 0 {
        return None;
    }
    let expected_mask = if arg_count == 64 {
        u64::MAX
    } else {
        (1u64 << arg_count) - 1
    };
    if used_mask != expected_mask {
        return None;
    }

    lits[arity] = (seg_start, bytes.len());
    let has_suffix = seg_start < bytes.len();

    Some(SimpleFormat {
        sig: HelperSig {
            arity: arity as u8,
            debug_mask,
            has_suffix,
        },
        raw,
        lits,
        args,
    })
}

#[derive(Default)]
struct BaxeAttributes {
    status: Option<Expr>,
    tag: Option<Expr>,
    code: Option<Expr>,
    message: Option<Expr>,
}

fn parse_baxe_attributes(variant: &syn::Variant) -> syn::Result<BaxeAttributes> {
    let mut attrs = BaxeAttributes::default();

    for attr in &variant.attrs {
        if attr.path().is_ident("baxe") {
            attr.parse_nested_meta(|meta| {
                let value = meta.value()?.parse::<Expr>()?;
                if meta.path.is_ident("status") {
                    attrs.status = Some(value);
                } else if meta.path.is_ident("tag") {
                    attrs.tag = Some(value);
                } else if meta.path.is_ident("code") {
                    attrs.code = Some(value);
                } else if meta.path.is_ident("message") {
                    attrs.message = Some(value);
                }
                Ok(())
            })?;
        }
    }

    Ok(attrs)
}

#[cfg(test)]
mod tests;
