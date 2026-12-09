//! Lumen core: foundational types and traits.
//!
//! Этот крейт — самый нижний в графе зависимостей. Все остальные крейты
//! Lumen зависят от него; он не зависит ни от одного из них. Сюда кладём
//! только то, что нужно более чем одному модулю.

// Долг по документации: файл написан до включения `missing_docs` и пока не
// покрыт. Область исключения — файл, а не крейт, поэтому НОВЫЙ файл обязан
// документировать публичный API. Счётчики по крейтам — docs/how-to-work/lint-policy.md §10.
#![allow(missing_docs)]

pub mod auth;
pub mod capability;
pub mod color;
pub mod cookie_banner;
pub mod crash;
pub mod deep_stack;
pub mod engine_flags;
pub mod error;
pub mod event;
pub mod ext;
pub mod form;
pub mod geom;
pub mod hash;
pub mod icc;
pub mod id_hash;
pub mod identity;
pub mod idn;
pub mod json;
pub mod memory_pressure;
pub mod module;
pub mod paint_worklet;
pub mod net_error;
#[cfg(test)]
mod net_error_corpus;
pub mod pcs;
pub mod profile;
pub mod punycode;
pub mod sandbox;
pub mod script_stall;
pub mod spell;
pub mod sri;
pub mod trace;
pub mod url;
pub mod url_display;
pub mod web_storage;

pub use auth::{generate_token, tokens_match};
pub use capability::{Capability, CapabilityToken};
pub use color::{ColorSpace, detect_color_space_from_icc};
pub use cookie_banner::CookieBannerMode;
pub use identity::{
    chrome_user_agent, identity_variant, set_identity_variant, Identity, IdentityProfile,
    IdentityVariant, UaData, UaFamily, CHROME_LUMEN_USER_AGENT, CHROME_MAJOR, CHROME_USER_AGENT,
    EDGE_USER_AGENT, FIREFOX_WIN_USER_AGENT,
};
pub use icc::{DataColorSpace, IccProfile, ProfileClass, ToneCurve, XyzNumber};
pub use pcs::{Lab, Xyz};
pub use crash::{format_crash_dump, write_crash_dump, CrashRecorder};
pub use deep_stack::{run_on_deep_stack, DEEP_TREE_STACK_BYTES};
pub use error::{Error, Result};
pub use event::{Event, FetchPriority, RequestStage, SubresourceKind, TabId};
pub use ext::{
    codepoint_in_face_ranges, match_face, BrowserSession, ClockMode, EventSink, FaceRecord,
    FontProvider, FontStyle, NORMAL_STRETCH_PERCENT,
    HyphenationProvider, NullBrowserSession, NullHyphenationProvider,
    JsError, JsResult, JsRuntime, JsValue, NoopEventSink, NullJsRuntime, SuspendedHeap,
    MemoryPressureLevel, MemoryPressureSource, NullMemoryPressureSource,
    CacheRegistry, EvictableCache,
    AiBackend, NullAiBackend,
};
pub use form::{
    decode_form_value, encode_form_multipart, encode_form_urlencoded, FormEntry, FormValue,
};
pub use json::{parse as parse_json, JsonError, JsonResult, JsonValue};
pub use geom::{Point, Rect, Size};
pub use module::Module;
pub use paint_worklet::{PaintImage, PaintRequest};
pub use sandbox::{parse_sandbox_value, SandboxFlags};
pub use sri::{DigestProvider, IntegrityList, SriAlgorithm, SriError, SriHash, SriResult};
pub use url::Url;
pub use web_storage::WebStorage;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
