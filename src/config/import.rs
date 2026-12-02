use laravel::config::Section;

/// Where `ryvr:import-php` reads from. Not Debug, so the password and the key stay out of logs.
#[derive(Clone, Section)]
pub struct Import {
    /// The PostgreSQL database of ryvr-php.
    #[env("RYVR_IMPORT_DATABASE")]
    pub database: Option<String>,
    /// The APP_KEY of ryvr-php, which sealed its secrets.
    #[env("RYVR_IMPORT_APP_KEY")]
    pub app_key: Option<String>,
}
