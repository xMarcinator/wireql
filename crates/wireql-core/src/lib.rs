//! The wireql wire format: values, binary requests and binary responses.
//!
//! Everything here is schema-directed: bytes cannot be read or written
//! without the [`Schema`] both sides share.

mod query;
mod response;
mod text;
mod value;
pub mod wire;

pub use query::{FieldSel, Op, Request, Sub, VERSION};
pub use response::{FieldError, Response};
pub use value::{check_leaf, literal_value, FromValue, ToValue, Value};
pub use wireql_schema as schema;
pub use wireql_schema::{Error, Result, Schema};
