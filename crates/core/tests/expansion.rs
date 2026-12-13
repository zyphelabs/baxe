#![allow(unused_variables)]

use axum::{http::StatusCode, response::IntoResponse};
use baxe::{baxe_error, error, BackendError};
use std::cell::{Cell, RefCell};
use std::fmt;

baxe_error!(String,);

thread_local! {
    static LOGS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static STATUS_CALLS: Cell<usize> = const { Cell::new(0) };
}

macro_rules! record {
    ($($args:tt)*) => {
        LOGS.with(|logs| logs.borrow_mut().push(format!($($args)*)))
    };
}

macro_rules! disabled_log {
    ($($args:tt)*) => {
        if false {
            let _ = format!($($args)*);
        }
    };
}

mod logger {
    pub(crate) use disabled_log as disabled;
    pub(crate) use record as error;
}

fn counted_status() -> StatusCode {
    STATUS_CALLS.with(|c| c.set(c.get() + 1));
    StatusCode::IM_A_TEAPOT
}

#[derive(Debug)]
pub struct FlagSensitive(&'static str);

impl fmt::Display for FlagSensitive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if f.alternate() {
            write!(f, "ALT({})", self.0)
        } else {
            f.write_str(self.0)
        }
    }
}

#[error]
enum Visible {
    #[baxe(status = StatusCode::NOT_FOUND, tag = "missing", code = 404, message = "Missing {{item}}")]
    Unit,
    #[baxe(status = StatusCode::BAD_REQUEST, tag = "tuple", code = 400, message = "{0:04}: {1:?}")]
    Tuple(u16, Vec<usize>),
    #[baxe(status = *status, tag = "named", code = *code, message = "{0}: {1:04}")]
    Named { status: StatusCode, code: u16 },
}

#[error(logMessageWith = logger::error)]
enum Logged {
    #[baxe(status = StatusCode::BAD_REQUEST, tag = "logged", code = 400, message = "Value {0}")]
    Value(String),
}

#[error(logMessageWith=logger::error, hideMessage)]
enum HiddenLogged {
    #[baxe(status = StatusCode::BAD_REQUEST, tag = "hidden", code = 400, message = "Secret {0}")]
    Value(String),
}

#[error(hideMessage)]
enum Hidden {
    #[baxe(status = StatusCode::BAD_REQUEST, tag = "hidden", code = 400, message = "Secret {0}")]
    Value(String),
}

#[error]
enum HelperFormatted {
    #[baxe(status = StatusCode::BAD_REQUEST, tag = "h1", code = 1, message = "First {0}: {1:?}")]
    First(FlagSensitive, Vec<usize>),
    #[baxe(status = StatusCode::BAD_REQUEST, tag = "h2", code = 2, message = "Second {0}: {1:?}")]
    Second(FlagSensitive, Vec<usize>),
    #[baxe(status = StatusCode::BAD_REQUEST, tag = "h3", code = 3, message = "With suffix {0} ({1:?})!")]
    WithSuffixA(String, Vec<usize>),
    #[baxe(status = StatusCode::BAD_REQUEST, tag = "h4", code = 4, message = "Also suffix {0} ({1:?}).")]
    WithSuffixB(&'static str, Vec<usize>),
    #[baxe(status = StatusCode::BAD_REQUEST, tag = "h5", code = 5, message = "Reordered {1} then {0}")]
    Reordered(String, u32),
    #[baxe(status = StatusCode::BAD_REQUEST, tag = "h6", code = 6, message = "Implicit {} and {}")]
    Implicit(String, u32),
    #[baxe(status = StatusCode::BAD_REQUEST, tag = "h7", code = 7, message = "Repeated {0} / {0:?}")]
    Repeated(String),
    #[baxe(status = StatusCode::BAD_REQUEST, tag = "h8", code = 8, message = "Escaped {{brace}} {0}")]
    EscapedMixed(String),
    #[baxe(status = StatusCode::BAD_REQUEST, tag = "h9", code = 9, message = "Named {0}: {1:?}")]
    NamedHelper {
        label: FlagSensitive,
        nums: Vec<usize>,
    },
    #[baxe(status = StatusCode::BAD_REQUEST, tag = "h10", code = format!("{arg0}").parse::<u16>().unwrap(), message = "Macro code {0}")]
    MacroCode(u16),
}

#[derive(Debug)]
pub struct RcCounter(std::rc::Rc<Cell<usize>>);

impl fmt::Display for RcCounter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.set(self.0.get() + 1);
        f.write_str("counted")
    }
}

#[error(logMessageWith = logger::error)]
enum OnceLoggedVisible {
    #[baxe(status = StatusCode::BAD_REQUEST, tag = "once_v", code = 1, message = "Msg: {0}")]
    Item(RcCounter),
}

#[error(logMessageWith = logger::disabled, hideMessage)]
enum DisabledLoggedHidden {
    #[baxe(status = StatusCode::BAD_REQUEST, tag = "once_h", code = 1, message = "Msg: {0}")]
    Item(RcCounter),
}

#[error]
enum CountedStatusEnum {
    #[baxe(status = counted_status(), tag = "teapot", code = 418, message = "Teapot")]
    Teapot,
}

mod no_unused_warnings {
    #![deny(unused_variables)]

    use axum::{http::StatusCode, response::IntoResponse};
    use baxe::{baxe_error, error, BackendError};

    baxe_error!(String,);

    #[error]
    pub enum CleanWarnings {
        #[baxe(status = StatusCode::BAD_REQUEST, tag = "a", code = 1, message = "A: {0}")]
        TupleA(String),
        #[baxe(status = StatusCode::BAD_REQUEST, tag = "b", code = 2, message = "B: {0}")]
        TupleB(String),
        #[baxe(status = StatusCode::NOT_FOUND, tag = "c", code = 3, message = "C: {0} {1}")]
        Named { left: String, right: u32 },
    }
}

mod custom_tag_compat {
    use axum::{http::StatusCode, response::IntoResponse};
    use baxe::{baxe_error, error, BackendError};
    use serde::Serialize;

    #[derive(Debug, Default, Clone, Serialize, PartialEq, Eq)]
    pub enum CustomTag {
        #[default]
        Fallback,
        Alpha,
    }

    impl std::fmt::Display for CustomTag {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                CustomTag::Fallback => f.write_str("FALLBACK"),
                CustomTag::Alpha => f.write_str("ALPHA"),
            }
        }
    }

    impl std::str::FromStr for CustomTag {
        type Err = ();

        fn from_str(s: &str) -> Result<Self, Self::Err> {
            match s {
                "ALPHA" => Ok(CustomTag::Alpha),
                _ => Err(()),
            }
        }
    }

    baxe_error!(CustomTag,);

    #[error]
    pub enum CustomErr {
        #[baxe(status = StatusCode::BAD_REQUEST, tag = CustomTag::Alpha, code = 1, message = "Alpha")]
        Alpha,
        #[baxe(status = StatusCode::BAD_REQUEST, tag = CustomTag::Fallback, code = 2, message = "Fallback")]
        Fallback,
    }

    #[error]
    pub enum CustomStrTagErr {
        #[baxe(status = StatusCode::BAD_REQUEST, tag = "ALPHA", code = 1, message = "Alpha")]
        Alpha,
        #[baxe(status = StatusCode::BAD_REQUEST, tag = "UNKNOWN_TAG", code = 2, message = "Unknown")]
        Unknown,
    }

    pub fn verify() {
        let a: BaxeError = CustomErr::Alpha.into();
        assert_eq!(a.error_tag, CustomTag::Alpha);
        let f: BaxeError = CustomErr::Fallback.into();
        assert_eq!(f.error_tag, CustomTag::Fallback);
        let sa: BaxeError = CustomStrTagErr::Alpha.into();
        assert_eq!(sa.error_tag, CustomTag::Alpha);
        let su: BaxeError = CustomStrTagErr::Unknown.into();
        assert_eq!(su.error_tag, CustomTag::Fallback);
    }
}

mod alias_string_tag {
    use baxe::baxe_error;

    type TagAlias = String;
    baxe_error!(TagAlias,);

    pub fn verify_no_reallocation() {
        let tag = String::from("reused_tag_buffer_without_reallocation");
        let ptr = tag.as_ptr();
        let err = BaxeError::new(axum::http::StatusCode::OK, None, 0, tag);
        assert_eq!(err.error_tag.as_ptr(), ptr);
    }
}

#[test]
fn formats_all_variant_shapes_and_preserves_metadata_bindings() {
    assert_eq!(Visible::Unit.to_string(), "Missing {item}");
    assert_eq!(Visible::Tuple(7, vec![1, 2]).to_string(), "0007: [1, 2]");
    let named = Visible::Named {
        status: StatusCode::CONFLICT,
        code: 12,
    };
    assert_eq!(named.to_string(), "409 Conflict: 0012");
    assert_eq!(named.to_status_code(), StatusCode::CONFLICT);
    assert_eq!(named.to_error_code(), 12);
    assert_eq!(named.to_error_tag().to_string(), "named");
    let response = named.into_response();
    assert_eq!(response.status(), StatusCode::CONFLICT);
}

#[test]
fn logs_with_spaced_options_and_keeps_the_message() {
    LOGS.with(|logs| logs.borrow_mut().clear());
    let error: BaxeError = Logged::Value("hello".into()).into();
    assert_eq!(error.message.as_deref(), Some("Value hello"));
    LOGS.with(|logs| assert_eq!(*logs.borrow(), ["Value hello"]));
}

#[test]
fn logs_with_compact_options_and_hides_the_message() {
    LOGS.with(|logs| logs.borrow_mut().clear());
    let error: BaxeError = HiddenLogged::Value("hello".into()).into();
    assert_eq!(error.message, None);
    assert_eq!(error.code, 400);
    assert_eq!(error.error_tag, "hidden");
    LOGS.with(|logs| assert_eq!(*logs.borrow(), ["Secret hello"]));
    let json = serde_json::to_value(error).unwrap();
    assert!(json.get("message").is_none());
}

#[test]
fn hides_without_logging() {
    LOGS.with(|logs| logs.borrow_mut().clear());
    let error: BaxeError = Hidden::Value("hello".into()).into();
    assert_eq!(error.message, None);
    LOGS.with(|logs| assert!(logs.borrow().is_empty()));
}

#[test]
fn helper_formatting_preserves_semantics_and_outer_flags() {
    let first = HelperFormatted::First(FlagSensitive("ok"), vec![1, 2]);
    assert_eq!(first.to_string(), "First ok: [1, 2]");
    // Outer `#` flag must NOT leak into inner Display/Debug arguments.
    assert_eq!(format!("{first:#}"), "First ok: [1, 2]");

    let second = HelperFormatted::Second(FlagSensitive("two"), vec![3]);
    assert_eq!(format!("{second:#}"), "Second two: [3]");

    let named = HelperFormatted::NamedHelper {
        label: FlagSensitive("lbl"),
        nums: vec![4, 5],
    };
    assert_eq!(format!("{named:#}"), "Named lbl: [4, 5]");

    assert_eq!(
        HelperFormatted::WithSuffixA("a".into(), vec![1]).to_string(),
        "With suffix a ([1])!"
    );
    assert_eq!(
        HelperFormatted::WithSuffixB("b", vec![2]).to_string(),
        "Also suffix b ([2])."
    );
    assert_eq!(
        HelperFormatted::Reordered("first".into(), 9).to_string(),
        "Reordered 9 then first"
    );
    assert_eq!(
        HelperFormatted::Implicit("x".into(), 42).to_string(),
        "Implicit x and 42"
    );
    assert_eq!(
        HelperFormatted::Repeated("hi".into()).to_string(),
        "Repeated hi / \"hi\""
    );
    assert_eq!(
        HelperFormatted::EscapedMixed("v".into()).to_string(),
        "Escaped {brace} v"
    );

    let macro_code = HelperFormatted::MacroCode(422);
    assert_eq!(macro_code.to_error_code(), 422);
    assert_eq!(macro_code.to_string(), "Macro code 422");
}

#[test]
fn logging_formats_once_when_visible_and_skips_when_disabled() {
    LOGS.with(|logs| logs.borrow_mut().clear());
    let counter = std::rc::Rc::new(Cell::new(0));
    let err: BaxeError = OnceLoggedVisible::Item(RcCounter(counter.clone())).into();
    assert_eq!(err.message.as_deref(), Some("Msg: counted"));
    assert_eq!(counter.get(), 1);
    LOGS.with(|logs| assert_eq!(*logs.borrow(), ["Msg: counted"]));

    let disabled_counter = std::rc::Rc::new(Cell::new(0));
    let hidden: BaxeError = DisabledLoggedHidden::Item(RcCounter(disabled_counter.clone())).into();
    assert_eq!(hidden.message, None);
    assert_eq!(disabled_counter.get(), 0);
}

#[test]
fn into_response_evaluates_status_once() {
    STATUS_CALLS.with(|c| c.set(0));
    let response = CountedStatusEnum::Teapot.into_response();
    assert_eq!(response.status(), StatusCode::IM_A_TEAPOT);
    assert_eq!(STATUS_CALLS.with(Cell::get), 1);
}

#[test]
fn baxe_error_reuses_string_tag_and_preserves_custom_from_str() {
    let tag = String::from("owned_tag_without_second_allocation");
    let ptr = tag.as_ptr();
    let err = BaxeError::new(StatusCode::BAD_REQUEST, None, 400, tag);
    assert_eq!(err.error_tag.as_ptr(), ptr);

    alias_string_tag::verify_no_reallocation();
    custom_tag_compat::verify();
}

#[test]
fn wildcard_variants_compile_under_deny_unused_variables() {
    let a = no_unused_warnings::CleanWarnings::TupleA("x".into());
    assert_eq!(a.to_string(), "A: x");
    assert_eq!(a.to_error_code(), 1);
    let n = no_unused_warnings::CleanWarnings::Named {
        left: "l".into(),
        right: 2,
    };
    assert_eq!(n.to_string(), "C: l 2");
    assert_eq!(n.to_status_code(), StatusCode::NOT_FOUND);
}
