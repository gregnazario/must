use crate::schema::{Config, RecipeType};
use must_core::Error;
use std::collections::HashSet;
use std::path::Path;

pub fn validate(config: &Config, path: &Path) -> must_core::Result<()> {
    let recipe_names: HashSet<&str> = config.recipe.keys().map(|s| s.as_str()).collect();

    for (name, recipe) in &config.recipe {
        for dep in &recipe.deps {
            if !recipe_names.contains(dep.as_str()) {
                return Err(Error::Config {
                    path: path.to_owned(),
                    message: format!("recipe '{name}' depends on '{dep}' which does not exist"),
                });
            }
        }

        let missing = match &recipe.recipe_type {
            RecipeType::Shell | RecipeType::Bridge => require_any_script(recipe, name),
            RecipeType::Npm => require_npm_script(recipe, name),
            RecipeType::RustBin | RecipeType::RustLib | RecipeType::RustTest => {
                require_field("package", recipe.package.as_ref(), name)
            }
            RecipeType::GoBin | RecipeType::GoTest => {
                require_field("package", recipe.package.as_ref(), name)
            }
            RecipeType::CBin | RecipeType::CLib => {
                require_non_empty_vec("sources", &recipe.sources, name)
            }
            RecipeType::TsBin | RecipeType::TsCheck | RecipeType::TsLint => {
                require_field("package", recipe.package.as_ref(), name)
            }
            RecipeType::PyBin | RecipeType::PyTest | RecipeType::PyLint => {
                require_field("package", recipe.package.as_ref(), name)
            }
            RecipeType::ZigBin | RecipeType::ZigTest => {
                require_field("package", recipe.package.as_ref(), name)
            }
            RecipeType::DockerBuild | RecipeType::DockerPush => {
                require_field("image", recipe.image.as_ref(), name)
            }
            RecipeType::Plugin => require_field("plugin", recipe.plugin.as_ref(), name),
            RecipeType::JavaBin | RecipeType::JavaTest => {
                require_field("package", recipe.package.as_ref(), name)
            }
            RecipeType::KotlinBin | RecipeType::KotlinTest => {
                require_field("package", recipe.package.as_ref(), name)
            }
            RecipeType::SwiftBin | RecipeType::SwiftTest => {
                require_field("package", recipe.package.as_ref(), name)
            }
            RecipeType::DotnetBuild | RecipeType::DotnetTest | RecipeType::DotnetPublish => {
                require_field("package", recipe.package.as_ref(), name)
            }
            RecipeType::RubyBin | RecipeType::RubyTest => {
                require_field("package", recipe.package.as_ref(), name)
            }
            RecipeType::DartBin | RecipeType::DartTest => {
                require_field("package", recipe.package.as_ref(), name)
            }
            RecipeType::ElixirBuild | RecipeType::ElixirTest => {
                require_field("package", recipe.package.as_ref(), name)
            }
            RecipeType::FlutterBuild | RecipeType::FlutterTest => {
                require_field("package", recipe.package.as_ref(), name)
            }
            RecipeType::NimBin | RecipeType::NimTest => {
                require_field("package", recipe.package.as_ref(), name)
            }
            RecipeType::PrecompiledBin => require_field("url", recipe.url.as_ref(), name),
        };

        if let Some(message) = missing {
            return Err(Error::Config {
                path: path.to_owned(),
                message,
            });
        }
    }

    Ok(())
}

fn require_any_script(recipe: &crate::schema::Recipe, recipe_name: &str) -> Option<String> {
    let has_script = recipe.script.as_ref().is_some_and(|s| !s.is_empty())
        || recipe.script_win.as_ref().is_some_and(|s| !s.is_empty())
        || !recipe.scripts.is_empty();
    if !has_script {
        return Some(format!(
            "recipe '{recipe_name}' is missing required field 'script'"
        ));
    }
    recipe
        .resolved_script()
        .is_none_or(|s| s.trim().is_empty())
        .then(|| {
            format!(
                "recipe '{recipe_name}' has no script for this platform; add `script` or a matching `scripts` entry"
            )
        })
}

fn require_npm_script(recipe: &crate::schema::Recipe, recipe_name: &str) -> Option<String> {
    if recipe.npm_script.as_ref().is_some_and(|s| !s.is_empty()) {
        return None;
    }
    require_any_script(recipe, recipe_name)
        .map(|message| message.replacen("'script'", "'npm_script' or 'script'", 1))
}

fn require_field(field: &str, value: Option<&String>, recipe_name: &str) -> Option<String> {
    value
        .is_none_or(|v| v.is_empty())
        .then(|| format!("recipe '{recipe_name}' is missing required field '{field}'"))
}

fn require_non_empty_vec(field: &str, vec: &[String], recipe_name: &str) -> Option<String> {
    vec.is_empty()
        .then(|| format!("recipe '{recipe_name}' is missing required field '{field}'"))
}
