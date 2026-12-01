use laravel::http::{Next, middleware};
use laravel::prelude::*;

use crate::domains::identity::User;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    ViewAnalytics,
    ExportData,
    UseApi,
    ManageGoals,
    ManageSites,
    ManageExclusions,
    ManageMembers,
    ManageApiKeys,
    ManageEmbeds,
    ManageInstall,
    ManageOwners,
}

impl Capability {
    pub const ALL: &[(Self, &str)] = &[
        (Self::ViewAnalytics, "analytics.view"),
        (Self::ExportData, "analytics.export"),
        (Self::UseApi, "api.use"),
        (Self::ManageGoals, "goals.manage"),
        (Self::ManageSites, "projects.manage"),
        (Self::ManageExclusions, "exclusions.manage"),
        (Self::ManageMembers, "members.manage"),
        (Self::ManageApiKeys, "api_keys.manage"),
        (Self::ManageEmbeds, "embeds.manage"),
        (Self::ManageInstall, "organization.manage"),
        (Self::ManageOwners, "owners.manage"),
    ];
}

#[middleware]
pub async fn require(
    Authenticated(user): Authenticated<User>,
    request: Request,
    next: Next,
    capability: Capability,
) -> laravel::Result<Response> {
    laravel::abort_unless(user.role.can(capability), 403)?;
    Ok(next.run(request).await)
}
