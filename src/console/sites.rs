use laravel::console::{Console, command};

use crate::domains::sites::{forms, normalize_host, store};

/// Add a site and print its tracking key.
#[command("ryvr:site-add")]
async fn site_add(
    /// The site's domain, such as example.com.
    domain: String,
    console: &mut Console,
) -> laravel::Result<u8> {
    if !forms::is_domain(&domain) {
        console.error("Enter a domain such as example.com.");
        return Ok(1);
    }
    let domain = normalize_host(&domain);
    let site = store::add(&domain, &domain, "UTC").await?;
    console.line(site.ingest_key);
    Ok(0)
}
