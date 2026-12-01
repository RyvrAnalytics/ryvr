//! Accounts, roles and sign-in.

mod login;
mod model;
mod registration;

use laravel::auth::{Authenticate, RedirectIfAuthenticated};
use laravel::prelude::*;

pub use model::{Role, User, UserFactory};

use crate::domains::reporting::index as home;

pub fn routes(route: &mut Router) {
    route.get("/", async || Redirect::to("/sites"));

    route.middleware(RedirectIfAuthenticated).group(|route| {
        route.get("/login", login::create);
        route.post("/login", login::store);
        route.get("/register", registration::create);
        route.post("/register", registration::store);
    });

    route.middleware(Authenticate).group(|route| {
        route.post("/logout", login::destroy);
    });
}
