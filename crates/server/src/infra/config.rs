use figment::{
    Figment,
    providers::{Env, Format, Serialized, Toml},
};
use serde::{Deserialize, Deserializer, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub host: String,
    pub port: u16,
    #[serde(default, deserialize_with = "deserialize_boolish")]
    pub json_logs: bool,
    pub tokio_workers: usize,
    pub tokio_max_blocking_threads: usize,
}

fn deserialize_boolish<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Boolish {
        Bool(bool),
        Int(i64),
        Str(String),
    }
    Ok(match Boolish::deserialize(deserializer)? {
        Boolish::Bool(v) => v,
        Boolish::Int(v) => v != 0,
        Boolish::Str(v) => matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
    })
}

impl Default for Config {
    fn default() -> Self {
        let profile = store::profile::get();
        Self {
            host: "127.0.0.1".into(),
            port: 20128,
            json_logs: false,
            tokio_workers: profile.tokio_workers,
            tokio_max_blocking_threads: profile.tokio_blocking_threads,
        }
    }
}

impl Config {
    pub fn load() -> Result<Arc<Self>, Box<figment::Error>> {
        let figment = Figment::new()
            .merge(Serialized::defaults(Config::default()))
            .merge(Toml::file("RapRouter.toml").nested())
            .merge(Env::prefixed("RAPROUTER_"));

        let config: Config = figment.extract().map_err(Box::new)?;
        Ok(Arc::new(config))
    }
}

#[cfg(test)]
mod tests {
    use super::Config;

    #[tokio::test]
    async fn env_underscore_fields_map() {
        let _guard = crate::tests::ENV_LOCK.lock().await;
        let old_logs = std::env::var_os("RAPROUTER_JSON_LOGS");
        let old_workers = std::env::var_os("RAPROUTER_TOKIO_WORKERS");
        unsafe {
            std::env::set_var("RAPROUTER_JSON_LOGS", "1");
            std::env::set_var("RAPROUTER_TOKIO_WORKERS", "2");
        }
        let config = Config::load().expect("config loads");
        assert!(config.json_logs);
        assert_eq!(config.tokio_workers, 2);
        unsafe {
            match old_logs {
                Some(v) => std::env::set_var("RAPROUTER_JSON_LOGS", v),
                None => std::env::remove_var("RAPROUTER_JSON_LOGS"),
            }
            match old_workers {
                Some(v) => std::env::set_var("RAPROUTER_TOKIO_WORKERS", v),
                None => std::env::remove_var("RAPROUTER_TOKIO_WORKERS"),
            }
        }
    }
}
