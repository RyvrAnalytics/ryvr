use laravel::console::{Console, command};

use crate::domains::identity::{User, reset, two_factor};

/// The address is not repeated: output ends up in logs.
const NO_ACCOUNT: &str = "No account uses that address.";

/// Print a link that sets a new password, for one hour.
#[command("ryvr:reset-password")]
async fn reset_password(
    /// The account's email address.
    email: String,
    console: &mut Console,
) -> laravel::Result<u8> {
    let Some(user) = User::by_email(&email).await? else {
        console.error(NO_ACCOUNT);
        return Ok(1);
    };
    console.line(reset::link(user.id).await?);
    Ok(0)
}

/// Turn off someone's two-factor authentication.
#[command("ryvr:disable-2fa")]
async fn disable_two_factor(
    /// The account's email address.
    email: String,
    console: &mut Console,
) -> laravel::Result<u8> {
    let Some(user) = User::by_email(&email).await? else {
        console.error(NO_ACCOUNT);
        return Ok(1);
    };
    two_factor::disable(user.id).await?;
    console.success("Two-factor authentication is off.");
    Ok(0)
}
