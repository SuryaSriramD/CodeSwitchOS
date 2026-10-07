//! Fixed ordinary-startup qualification components. These do not activate
//! production admission or mint an ordinary runtime qualification.
#[path = "ordinary_egress_recipe.rs"]
pub mod egress_recipe;
#[path = "ordinary_startup_protocol.rs"]
pub mod protocol;
#[path = "ordinary_startup_recipe.rs"]
pub mod recipe;
