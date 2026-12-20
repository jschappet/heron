use std::env;

use config::{Config, ConfigError, Environment, File};
use serde_derive::Deserialize;

#[derive(Debug, Deserialize, Clone, Default)]
#[allow(unused)]
pub struct Database {
    pub url: String,
    pub migration: String,
}

#[derive(Debug, Deserialize, Clone, Default)]
#[allow(unused)]
pub struct Gpt {
    pub api_key: String, 
    pub url: String,
    pub max_tokens: u32,
    pub model: String,
    pub temperature: f32,
}

#[derive(Debug, Deserialize, Clone, Default)]
#[allow(unused)]
pub struct WebConfig {
    pub host: String,
    pub port: String,
    pub context_path: String,
    pub cookie_key: String,
    pub cookie_name: String,
    pub login_url: String, 
    pub upload_dir: String,
    pub image_site_path: String,
    pub iot_device_token: String,
    pub iot_storage_dir: String,
}


#[derive(Debug, Deserialize, Clone, Default)]
#[allow(unused)]
pub struct SmtpConfig {
    pub server: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    
}

#[derive(Debug, Deserialize, Clone, Default)]
#[allow(unused)]
pub struct Email {
    pub smtp_from_email: String,
    pub verify_token_subject: String,
    pub verify_token_text: String,
    pub base_url: String,
    pub reset_password_subject: String,
}

#[derive(Debug, Deserialize, Clone, Default)]
#[allow(unused)]
pub struct Twilio {
    pub account_sid: String,
    pub auth_token: String,
    pub phone_number: String,
}

#[derive(Debug, Deserialize, Clone, Default)]
#[allow(unused)]
pub struct SmsGate {
    pub host: String,
    pub username: String,
    pub password: String,
}


#[derive(Debug, Deserialize, Clone, Default, PartialEq, Eq, Hash)]

pub enum DeployedEnvironment {
    #[serde(rename = "development")]
    #[default]
    Development,
    Staging,
    Production,
}

#[derive(Deserialize, Clone, Default)]
pub struct Github {
    #[serde(default)]
    pub skagit_issues_token: String,
}

impl std::fmt::Debug for Github {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Github { skagit_issues_token: [redacted] }")
    }
}

#[derive(Debug, Deserialize, Clone, Default)]
#[allow(unused)]
pub struct Settings {
    pub environment: DeployedEnvironment,

    pub debug: String,
    pub database: Database,
    pub web_config: WebConfig,
    pub twilio: Twilio,
    pub smsgate: SmsGate,
    pub email: Email,
    pub smtp: SmtpConfig,
    pub gpt: Gpt,
    #[serde(default)]
    pub github: Github,
    pub templates: String,
    #[serde(default)]
    pub dev_sites: Vec<crate::dev_sites::DevSite>,
}

impl Settings {
    
    pub fn active_dev_sites(&self) -> Vec<crate::dev_sites::DevSite> {
        if cfg!(debug_assertions) && self.environment == DeployedEnvironment::Development {
            self.dev_sites.clone()
        } else {
            Vec::new()
        }
    }

    pub fn get_bind(self) -> String {
        format!("{}:{}", self.web_config.host, self.web_config.port)
    } 

    pub fn new() -> Result<Self, ConfigError> {
        let run_mode = env::var("RUN_MODE").unwrap_or_else(|_| "development".into());

        let s = Config::builder()
            // Start off by merging in the "default" configuration file
            .add_source(File::with_name("config/application"))
            // Add in the current environment file
            // Default to 'development' env
            // Note that this file is _optional_
            .add_source(
                File::with_name(&format!("config/{run_mode}"))
                    .required(false),
            )
            // Add in a local configuration file
            // This file shouldn't be checked in to git
            .add_source(Environment::with_prefix("APP_"))
            // You may also programmatically change settings
            //.set_override("database.url", "postgres://")?
            .build()?;

        // Now that we're done, let's access our configuration
        //println!("debug: {:?}", s.get_bool("debug"));
        //println!("database: {:?}", s.get::<String>("database.url"));

        // You can deserialize (and thus freeze) the entire configuration as
        s.try_deserialize()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_issue_token_loads_from_toml_and_is_redacted() {
        let config = Config::builder()
            .add_source(File::from_str(
                "[github]\nskagit_issues_token = 'test-only-token'",
                config::FileFormat::Toml,
            ))
            .build().unwrap();
        let github: Github = config.get("github").unwrap();
        assert_eq!(github.skagit_issues_token, "test-only-token");
        assert!(!format!("{github:?}").contains("test-only-token"));
        assert!(Settings::default().github.skagit_issues_token.is_empty());
    }
}
