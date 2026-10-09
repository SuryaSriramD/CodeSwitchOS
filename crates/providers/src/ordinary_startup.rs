//! Fixed ordinary-startup qualification components. These do not activate
//! production admission or mint an ordinary runtime qualification.
#[path = "ordinary_egress_recipe.rs"]
pub mod egress_recipe;
#[path = "ordinary_startup_protocol.rs"]
pub mod protocol;
#[path = "ordinary_startup_recipe.rs"]
pub mod recipe;

#[path = "ordinary_coordinator_recipe.rs"]
pub mod coordinator_recipe;

#[path = "ordinary_responses_recipe.rs"]
pub mod responses_recipe;
