use crate::schema::{Config, IncludeFragment};
use crate::validate;
use must_core::Error;
use std::path::Path;

pub fn load_config(path: &Path) -> must_core::Result<Config> {
    let content = std::fs::read_to_string(path).map_err(|e| Error::Config {
        path: path.to_owned(),
        message: format!("could not read file: {e}"),
    })?;
    let mut config: Config =
        toml::from_str(&content).map_err(|e| config_error(path, e.to_string(), ""))?;

    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));

    for include_path in &config.project.include {
        let full_path = base_dir.join(include_path);
        let inc_content = std::fs::read_to_string(&full_path).map_err(|e| Error::Config {
            path: full_path.clone(),
            message: format!("could not read include: {e}"),
        })?;
        let fragment: IncludeFragment = toml::from_str(&inc_content)
            .map_err(|e| config_error(&full_path, e.to_string(), "invalid include: "))?;

        for (k, v) in fragment.env.global {
            config.env.global.entry(k).or_insert(v);
        }
        for (k, v) in fragment.targets {
            config.targets.entry(k).or_insert(v);
        }
        for (k, v) in fragment.recipe {
            config.recipe.entry(k).or_insert(v);
        }
    }

    validate::validate(&config, path)?;
    Ok(config)
}

fn config_error(path: &Path, message: String, context: &str) -> Error {
    let mut message = format!("{context}{message}");
    if let Some(field) = closest_field(&message) {
        message.push_str(&format!("\ndid you mean `{field}`?"));
    }
    Error::Config {
        path: path.to_owned(),
        message,
    }
}

fn closest_field(message: &str) -> Option<&str> {
    let (_, tail) = message.split_once("unknown field `")?;
    let (unknown, expected) = tail.split_once("`, expected")?;
    let unknown = normalize(unknown);
    let len = unknown.chars().count();
    if len < 4 {
        return None;
    }
    let max_distance = if len >= 8 { 2 } else { 1 };
    expected
        .split('`')
        .skip(1)
        .step_by(2)
        .map(|field| (distance(&unknown, &normalize(field)), field))
        .filter(|(distance, _)| *distance <= max_distance)
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, field)| field)
}

fn distance(a: &str, b: &str) -> usize {
    if a == b { 0 } else { edit_distance(a, b) }
}

fn normalize(field: &str) -> String {
    field
        .chars()
        .filter(|c| *c != '_' && *c != '-')
        .flat_map(char::to_lowercase)
        .collect()
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut current = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let substitute = previous[j] + usize::from(ca != *cb);
            current.push(substitute.min(previous[j + 1] + 1).min(current[j] + 1));
        }
        previous = current;
    }
    previous[b.len()]
}
