use crate::domains::gate::Capability;
use laravel::auth::{Authenticatable, RememberToken};
use laravel::hash::PasswordHash;
use laravel::model::{Faker, IntoCreate, create, factory, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What someone may do. Only `can` says what a role allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Owner,
    Admin,
    Analyst,
    Viewer,
}

impl Role {
    pub const ALL: [Self; 4] = [Self::Owner, Self::Admin, Self::Analyst, Self::Viewer];

    pub fn name(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Admin => "admin",
            Self::Analyst => "analyst",
            Self::Viewer => "viewer",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Owner => "Owner",
            Self::Admin => "Admin",
            Self::Analyst => "Analyst",
            Self::Viewer => "Viewer",
        }
    }

    pub fn can(self, capability: Capability) -> bool {
        use Capability::*;
        match capability {
            ViewAnalytics | ExportData => true,
            ManageGoals | UseApi => matches!(self, Self::Owner | Self::Admin | Self::Analyst),
            ManageSites | ManageExclusions | ManageMembers | ManageApiKeys | ManageEmbeds => {
                matches!(self, Self::Owner | Self::Admin)
            }
            ManageInstall | ManageOwners => self == Self::Owner,
        }
    }

    pub fn abilities(self) -> BTreeMap<&'static str, bool> {
        Capability::ALL.iter().map(|&(cap, key)| (key, self.can(cap))).collect()
    }
}

#[model]
#[derive(Authenticatable)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub email: String,
    pub role: Role,
    /// The language this person chose, if any.
    pub locale: Option<String>,
    #[serde(skip)]
    pub password: PasswordHash,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl User {
    /// Addresses are kept in lower case.
    pub async fn by_email(email: &str) -> laravel::Result<Option<Self>> {
        Self::first_where(Self::email.eq(email.trim().to_lowercase())).await
    }
}

#[factory(User)]
pub struct UserFactory;

impl UserFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<User> {
        create!(User {
            name: fake.name(),
            email: fake.unique().email(),
            role: Role::Owner,
            password: "a long enough password",
        })
    }
}
