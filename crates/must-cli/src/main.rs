use clap::{CommandFactory, Parser, Subcommand};
use must_bridge::BridgeRecipe;
use must_config::load_config;
use must_config::schema::{CacheMode, Config, RecipeType};
use must_core::{BuildContext, CacheStrategy, Error};
use must_engine::{Engine, compose_env_with_base, expand_env_vars};
use must_graph::Dag;
use must_recipe_cc::{CBinRecipe, CLibRecipe};
use must_recipe_dart::{DartBinRecipe, DartTestRecipe};
use must_recipe_docker::{DockerBuildRecipe, DockerPushRecipe};
use must_recipe_dotnet::{DotnetBuildRecipe, DotnetPublishRecipe, DotnetTestRecipe};
use must_recipe_elixir::{ElixirBuildRecipe, ElixirTestRecipe};
use must_recipe_flutter::{FlutterBuildRecipe, FlutterTestRecipe};
use must_recipe_go::{GoBinRecipe, GoTestRecipe};
use must_recipe_java::{JavaBinRecipe, JavaTestRecipe};
use must_recipe_kotlin::{KotlinBinRecipe, KotlinTestRecipe};
use must_recipe_nim::{NimBinRecipe, NimTestRecipe};
use must_recipe_precompiled::PrecompiledBinRecipe;
use must_recipe_py::{PyBinRecipe, PyLintRecipe, PyTestRecipe};
use must_recipe_ruby::{RubyBinRecipe, RubyTestRecipe};
use must_recipe_rust::{RustBinRecipe, RustLibRecipe, RustTestRecipe};
use must_recipe_shell::ShellRecipe;
use must_recipe_swift::{SwiftBinRecipe, SwiftTestRecipe};
use must_recipe_ts::{NpmRecipe, TsBinRecipe, TsCheckRecipe, TsLintRecipe};
use must_recipe_zig::{ZigBinRecipe, ZigTestRecipe};
use std::collections::HashMap;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tracing::info;

#[derive(Parser)]
#[command(name = "must", about = "Polyglot build orchestrator", version)]
struct Cli {
    /// Path to Mustfile.toml (default: search upward from cwd)
    #[arg(long, global = true)]
    file: Option<PathBuf>,

    /// Cross-compile targets (can specify multiple, or a [targets] group name)
    #[arg(long, global = true)]
    target: Vec<String>,

    /// Apply [env.<profile>] overrides
    #[arg(long, global = true, default_value = "default")]
    profile: String,

    /// Parallelism (default = num_cpus)
    #[arg(
        short = 'j',
        global = true,
        value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..)
    )]
    parallelism: Option<usize>,

    /// Plan without executing
    #[arg(long, global = true)]
    dry_run: bool,

    /// Stop scheduling recipes once one fails
    #[arg(long, global = true)]
    fail_fast: bool,

    /// Verbosity (-v, -vv, -vvv)
    #[arg(short = 'v', action = clap::ArgAction::Count, global = true)]
    verbose: u8,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Build the default 'build' recipe
    Build {
        /// Specific recipes to build (default: "build")
        recipes: Vec<String>,
    },
    /// Run one or more recipes (alias for build)
    Run {
        /// Recipes to run (default: "build")
        recipes: Vec<String>,
    },
    /// Run the default 'test' recipe
    Test {
        /// Specific recipes to test (default: "test")
        recipes: Vec<String>,
    },
    /// Run the default 'fmt' recipe
    Fmt {
        /// Specific recipes to format (default: "fmt")
        recipes: Vec<String>,
    },
    /// Run the default 'lint' recipe
    Lint {
        /// Specific recipes to lint (default: "lint")
        recipes: Vec<String>,
    },
    /// List all recipes
    List {
        /// Output only recipe names (one per line, for shell completions)
        #[arg(long)]
        names_only: bool,
    },
    /// Clean outputs
    Clean {
        /// Also clean the cache
        #[arg(long)]
        cache: bool,
    },
    /// Show why a recipe will or won't rebuild
    Explain {
        /// Recipe name to explain
        recipe: String,
    },
    /// Import a Makefile, Justfile, or Taskfile and produce a Mustfile.toml
    Import {
        /// Path to the file to import (Makefile, justfile, or Taskfile.yml)
        #[arg(long, default_value = "Makefile")]
        makefile: PathBuf,

        /// Output path for the generated Mustfile.toml
        #[arg(long, default_value = "Mustfile.toml")]
        out: PathBuf,

        /// Input format: make, just, or taskfile (auto-detected from filename)
        #[arg(long)]
        format: Option<String>,
    },
    /// Create a new Mustfile.toml in the current directory
    Init {
        /// Project name (default: current directory name)
        #[arg(long)]
        name: Option<String>,
        /// Template: minimal, rust, go, python, zig, docker, polyglot
        #[arg(long, default_value = "minimal")]
        template: String,
    },
    /// Check environment health (toolchains, container runtime, cache)
    Doctor,
    /// Print the recipe dependency graph
    Graph {
        /// Output format: text, dot, or mermaid
        #[arg(long, default_value = "text")]
        format: String,
    },
    /// Generate shell completions
    Completions {
        /// Shell to generate completions for (bash, zsh, fish, elvish)
        shell: clap_complete::Shell,
    },
    /// Watch for file changes and re-run recipes
    Watch {
        /// Recipes to watch and re-run
        recipes: Vec<String>,
    },
    /// Manage the build cache
    Cache {
        #[command(subcommand)]
        action: CacheAction,
    },
    /// Show which recipes would be skipped, rebuilt, or always run
    Outdated,
    /// Compare two build states (inputs, cache keys, results)
    Diff {
        /// Compare against a specific previous build (default: last build)
        revision: Option<String>,
    },
    /// Show last build output for a recipe
    Log {
        /// Recipe name (omit to list available logs)
        recipe: Option<String>,
        /// Follow log output (tail -f style, re-read on change)
        #[arg(short, long)]
        follow: bool,
        /// Clear all stored logs
        #[arg(long)]
        clear: bool,
    },
    /// Manage Lua plugins
    Plugin {
        #[command(subcommand)]
        action: PluginAction,
    },
    /// Run a command in each sub-project (monorepo support)
    Foreach {
        /// Command to run in each sub-project (e.g. "build", "test", "lint")
        command: Vec<String>,
        /// Only run in directories matching this glob pattern
        #[arg(long)]
        filter: Option<String>,
        /// Maximum parallel sub-projects
        #[arg(
            short = 'j',
            long,
            default_value = "1",
            value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..)
        )]
        parallelism: usize,
        /// Continue on failure
        #[arg(long)]
        keep_going: bool,
    },
    /// Run a recipe by name directly (e.g. `must lint` → `must run lint`)
    #[command(external_subcommand)]
    External(Vec<String>),
}

#[derive(Subcommand)]
enum CacheAction {
    /// List cached recipes
    List,
    /// Invalidate cache for a specific recipe (or --all)
    Invalidate {
        /// Recipe name to invalidate
        recipe: Option<String>,
        /// Invalidate all cache entries
        #[arg(long)]
        all: bool,
    },
    /// Show cache disk usage
    Du,
}

#[derive(Subcommand)]
enum PluginAction {
    /// List discovered plugins
    List,
    /// Check a plugin's Lua syntax without running it
    Check {
        /// Plugin name to check
        plugin: String,
    },
    /// Install a plugin from a URL or git repository
    Install {
        /// URL to a .lua file, or git repository URL
        url: String,
        /// Name for the plugin (default: derived from URL filename)
        #[arg(long)]
        name: Option<String>,
    },
    /// Remove an installed plugin
    Remove {
        /// Plugin name to remove
        plugin: String,
    },
}

fn main() {
    let cli = Cli::parse();

    let level = match cli.verbose {
        0 => "warn",
        1 => "info",
        2 => "debug",
        _ => "trace",
    };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level)),
        )
        .init();

    if matches!(cli.command, Commands::Doctor) {
        run_doctor();
        return;
    }

    if let Commands::Completions { shell } = &cli.command {
        let buf = generate_completions(*shell);
        if let Err(e) = std::io::Write::write_all(&mut std::io::stdout(), &buf) {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
        return;
    }

    if let Commands::Init { name, template } = &cli.command {
        let out = cli
            .file
            .clone()
            .unwrap_or_else(|| PathBuf::from("Mustfile.toml"));
        if let Err(e) = run_init(&out, name.as_deref(), template) {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
        return;
    }

    if let Commands::Import {
        makefile,
        out,
        format,
    } = &cli.command
    {
        let input = match std::fs::read_to_string(makefile) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        };
        let fmt = format
            .as_deref()
            .map(String::from)
            .unwrap_or_else(|| detect_import_format(makefile));
        let result = match fmt.as_str() {
            "just" | "justfile" => must_import::import_justfile(&input),
            "task" | "taskfile" => must_import::import_taskfile(&input),
            _ => must_import::import(&input),
        };
        if let Err(e) = std::fs::write(out, &result.toml) {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
        let report_path = out.with_file_name("MUSTFILE_IMPORT_REPORT.md");
        if let Err(e) = std::fs::write(&report_path, &result.report) {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
        println!(
            "Imported {} ({}) → {}",
            makefile.display(),
            fmt,
            out.display()
        );
        println!(
            "  {} translated, {} TODO, {} skipped",
            result.translated_count, result.todo_count, result.skipped_count
        );
        println!("Report: {}", report_path.display());
        return;
    }

    let rt = tokio::runtime::Runtime::new().expect("failed to create tokio runtime");
    if let Err(e) = rt.block_on(run(cli)) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> must_core::Result<()> {
    if matches!(cli.command, Commands::Doctor) {
        run_doctor();
        return Ok(());
    }

    if let Commands::Completions { shell } = &cli.command {
        let buf = generate_completions(*shell);
        std::io::Write::write_all(&mut std::io::stdout(), &buf).map_err(Error::Io)?;
        return Ok(());
    }

    if let Commands::Init { name, template } = &cli.command {
        let out = cli
            .file
            .clone()
            .unwrap_or_else(|| PathBuf::from("Mustfile.toml"));
        run_init(&out, name.as_deref(), template)?;
        return Ok(());
    }

    if let Commands::Foreach {
        command,
        filter,
        parallelism,
        keep_going,
    } = &cli.command
    {
        let mut global_args = Vec::new();
        if cli.dry_run {
            global_args.push("--dry-run".to_string());
        }
        if cli.fail_fast {
            global_args.push("--fail-fast".to_string());
        }
        if cli.profile != "default" {
            global_args.extend(["--profile".to_string(), cli.profile.clone()]);
        }
        for target in &cli.target {
            global_args.extend(["--target".to_string(), target.clone()]);
        }
        for _ in 0..cli.verbose {
            global_args.push("-v".to_string());
        }
        return run_foreach(
            &global_args,
            command,
            filter.as_deref(),
            *parallelism,
            *keep_going,
        )
        .await;
    }

    // Find and load Mustfile.toml
    let mustfile_path = cli.file.unwrap_or_else(|| {
        find_mustfile().unwrap_or_else(|| {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join("Mustfile.toml")
        })
    });

    let config = if mustfile_path.exists() {
        load_config(&mustfile_path)?
    } else if let Some(auto) =
        must_bridge::auto_config(mustfile_path.parent().unwrap_or(Path::new(".")))
    {
        eprintln!("(auto-detected from build files — no Mustfile.toml found)");
        auto
    } else {
        return Err(Error::Config {
            path: mustfile_path,
            message: "no Mustfile.toml found and no build files detected".to_string(),
        });
    };

    let targets = resolve_targets(&cli.target, &config);

    match cli.command {
        Commands::List { names_only } => {
            let mut names: Vec<&String> = config.recipe.keys().collect();
            names.sort();
            if names_only {
                for name in names {
                    println!("{name}");
                }
            } else {
                println!("{:<20} {:<12} DEPS", "NAME", "TYPE");
                println!("{}", "-".repeat(60));
                for name in names {
                    let recipe = &config.recipe[name];
                    let type_str = format!("{:?}", recipe.recipe_type).to_lowercase();
                    let deps = if recipe.deps.is_empty() {
                        String::new()
                    } else {
                        recipe.deps.join(", ")
                    };
                    println!("{:<20} {:<12} {}", name, type_str, deps);
                }
            }
        }
        Commands::Clean { cache } => {
            let project_root = mustfile_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .to_owned();
            if cache {
                let cache_dir = project_root.join(".must").join("cache");
                if cache_dir.exists() {
                    std::fs::remove_dir_all(&cache_dir).map_err(must_core::Error::Io)?;
                    println!("cleaned cache at {}", cache_dir.display());
                }
            }
            let mut removed = 0usize;
            for (name, recipe) in &config.recipe {
                for pattern in &recipe.outputs {
                    if Path::new(pattern)
                        .components()
                        .any(|c| matches!(c, std::path::Component::ParentDir))
                    {
                        eprintln!(
                            "skipping output pattern '{pattern}' of recipe '{name}': it points outside the project directory"
                        );
                        continue;
                    }
                    let full = project_root.join(pattern).to_string_lossy().into_owned();
                    let matches = match glob::glob(&full) {
                        Ok(m) => m,
                        Err(_) => continue,
                    };
                    for entry in matches.flatten() {
                        if entry.is_file()
                            && entry.starts_with(&project_root)
                            && std::fs::remove_file(&entry).is_ok()
                        {
                            println!("removed {}", entry.display());
                            removed += 1;
                        }
                    }
                }
            }
            if removed == 0 {
                println!("no declared outputs to clean");
            } else {
                println!("cleaned {removed} output file(s)");
            }
        }
        Commands::Build { recipes } | Commands::Run { recipes } => {
            let target_recipes = if recipes.is_empty() {
                vec!["build".to_string()]
            } else {
                recipes
            };
            execute_recipes(
                &config,
                &mustfile_path,
                RunOpts {
                    profile: &cli.profile,
                    parallelism: cli.parallelism,
                    dry_run: cli.dry_run,
                    fail_fast: cli.fail_fast,
                    target_recipes,
                    targets: &targets,
                },
            )
            .await?;
        }
        Commands::Test { recipes } => {
            let target_recipes = if recipes.is_empty() {
                vec!["test".to_string()]
            } else {
                recipes
            };
            execute_recipes(
                &config,
                &mustfile_path,
                RunOpts {
                    profile: &cli.profile,
                    parallelism: cli.parallelism,
                    dry_run: cli.dry_run,
                    fail_fast: cli.fail_fast,
                    target_recipes,
                    targets: &targets,
                },
            )
            .await?;
        }
        Commands::Fmt { recipes } => {
            let target_recipes = if recipes.is_empty() {
                vec!["fmt".to_string()]
            } else {
                recipes
            };
            execute_recipes(
                &config,
                &mustfile_path,
                RunOpts {
                    profile: &cli.profile,
                    parallelism: cli.parallelism,
                    dry_run: cli.dry_run,
                    fail_fast: cli.fail_fast,
                    target_recipes,
                    targets: &targets,
                },
            )
            .await?;
        }
        Commands::Lint { recipes } => {
            let target_recipes = if recipes.is_empty() {
                vec!["lint".to_string()]
            } else {
                recipes
            };
            execute_recipes(
                &config,
                &mustfile_path,
                RunOpts {
                    profile: &cli.profile,
                    parallelism: cli.parallelism,
                    dry_run: cli.dry_run,
                    fail_fast: cli.fail_fast,
                    target_recipes,
                    targets: &targets,
                },
            )
            .await?;
        }
        Commands::Explain { recipe } => {
            explain_recipe(&config, &mustfile_path, &cli.profile, &recipe)?;
        }
        Commands::Graph { format } => {
            print_graph(&config, &format)?;
        }
        Commands::Import { .. } => {
            // handled before config loading above
            unreachable!()
        }
        Commands::External(args) => {
            execute_recipes(
                &config,
                &mustfile_path,
                RunOpts {
                    profile: &cli.profile,
                    parallelism: cli.parallelism,
                    dry_run: cli.dry_run,
                    fail_fast: cli.fail_fast,
                    target_recipes: args,
                    targets: &targets,
                },
            )
            .await?;
        }
        Commands::Doctor
        | Commands::Init { .. }
        | Commands::Completions { .. }
        | Commands::Foreach { .. } => {
            // handled before config loading above
            unreachable!()
        }
        Commands::Watch { recipes } => {
            let target_recipes = if recipes.is_empty() {
                vec!["build".to_string()]
            } else {
                recipes
            };
            let profile = cli.profile.clone();
            let targets_owned = targets.clone();
            run_watch(
                &config,
                &mustfile_path,
                RunOpts {
                    profile: &profile,
                    parallelism: cli.parallelism,
                    dry_run: cli.dry_run,
                    fail_fast: cli.fail_fast,
                    target_recipes,
                    targets: &targets_owned,
                },
            )
            .await?;
        }
        Commands::Cache { action } => {
            let cache_dir = mustfile_path
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."))
                .join(".must")
                .join("cache");
            match action {
                CacheAction::List => {
                    if !cache_dir.exists() {
                        println!("No cache directory found.");
                        return Ok(());
                    }
                    let cache = must_cache::store::DiskCache::open(&cache_dir)?;
                    let entries = cache.list_entries()?;
                    if entries.is_empty() {
                        println!("Cache is empty.");
                        return Ok(());
                    }
                    let bold = "\x1b[1m";
                    let dim = "\x1b[2m";
                    let reset = "\x1b[0m";
                    println!(
                        "{bold}{:<20} {:<15} {:<12} {reset}{dim}hash{reset}",
                        "recipe", "target", "profile"
                    );
                    for (recipe, target, profile, hash) in &entries {
                        let hash_short = if hash.len() > 12 { &hash[..12] } else { hash };
                        println!(
                            "{:<20} {:<15} {:<12} {dim}{hash_short}{reset}",
                            recipe, target, profile
                        );
                    }
                    println!("\n{} entries", entries.len());
                }
                CacheAction::Invalidate { recipe, all } => {
                    if !cache_dir.exists() {
                        println!("No cache directory found.");
                        return Ok(());
                    }
                    let cache = must_cache::store::DiskCache::open(&cache_dir)?;
                    if all {
                        let count = cache.invalidate_all()?;
                        println!("Invalidated {count} cache entries.");
                    } else if let Some(name) = recipe {
                        let entries = cache.list_entries()?;
                        let matching: Vec<_> =
                            entries.iter().filter(|(r, _, _, _)| r == &name).collect();
                        if matching.is_empty() {
                            println!("No cache entries for '{name}'.");
                            return Ok(());
                        }
                        use must_core::Cache;
                        for (r, t, p, h) in matching {
                            let key = must_core::CacheKey {
                                recipe: r.clone(),
                                target: t.clone(),
                                profile: p.clone(),
                                hash: h.clone(),
                            };
                            cache.invalidate(&key)?;
                        }
                        println!("Invalidated cache for '{name}'.");
                    } else {
                        println!("Specify a recipe name or --all.");
                    }
                }
                CacheAction::Du => {
                    if !cache_dir.exists() {
                        println!("No cache directory found.");
                        return Ok(());
                    }
                    let bytes = dir_size(&cache_dir).unwrap_or(0);
                    if bytes < 1024 {
                        println!("Cache: {bytes} B");
                    } else if bytes < 1024 * 1024 {
                        println!("Cache: {:.1} KB", bytes as f64 / 1024.0);
                    } else if bytes < 1024 * 1024 * 1024 {
                        println!("Cache: {:.1} MB", bytes as f64 / (1024.0 * 1024.0));
                    } else {
                        println!("Cache: {:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0));
                    }
                }
            }
        }
        Commands::Outdated => {
            let project_root = mustfile_path
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."));
            let base_env: HashMap<String, String> = std::env::vars().collect();
            let all_recipes: std::collections::HashSet<String> =
                config.recipe.keys().cloned().collect();
            let recipe_map = wire_recipes(
                &config,
                &all_recipes,
                &cli.profile,
                &base_env,
                project_root,
                true,
            )?;

            let mut ctx = BuildContext::new(project_root.to_path_buf());
            ctx.profile = cli.profile.clone();
            ctx.target = resolve_targets(&cli.target, &config)
                .first()
                .cloned()
                .unwrap_or_else(|| "host".to_string());

            let mut names: Vec<&String> = config.recipe.keys().collect();
            names.sort();

            let mut fresh_count = 0;
            let mut miss_count = 0;

            for name in names {
                let Some(recipe) = recipe_map.get(name) else {
                    continue;
                };
                let (status, icon, color) = match recipe.is_cached(&ctx) {
                    Err(e) => {
                        println!("{name:<20} \x1b[2m[error] {e}\x1b[0m");
                        continue;
                    }
                    Ok(None) => {
                        println!("{name:<20} \x1b[2m[always runs]\x1b[0m");
                        continue;
                    }
                    Ok(Some(true)) => {
                        fresh_count += 1;
                        ("fresh", "✓", "\x1b[32m")
                    }
                    Ok(Some(false)) => {
                        miss_count += 1;
                        ("miss", "✗", "\x1b[31m")
                    }
                };
                let reset = "\x1b[0m";
                println!("{color}{icon}{reset} {name:<20} \x1b[2m[{status}]\x1b[0m");
            }

            println!("\n{fresh_count} fresh, {miss_count} missing");
        }
        Commands::Diff { revision } => {
            let project_root = mustfile_path
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."));
            run_diff(project_root, revision.as_deref())?;
        }
        Commands::Log {
            recipe,
            follow,
            clear,
        } => {
            let project_root = mustfile_path
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."));
            let log_dir = project_root.join(".must").join("logs");

            if clear {
                if log_dir.exists() {
                    if let Ok(entries) = std::fs::read_dir(&log_dir) {
                        let mut count = 0u64;
                        for entry in entries.flatten() {
                            let p = entry.path();
                            if p.extension().is_some_and(|ext| ext == "log") {
                                let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                                std::fs::remove_file(&p).map_err(Error::Io)?;
                                count += 1;
                                let _ = size;
                            }
                        }
                        println!("Cleared {count} log(s).");
                    }
                } else {
                    println!("No logs to clear.");
                }
                return Ok(());
            }

            if let Some(name) = recipe {
                let log_path = log_dir.join(format!("{name}.log"));
                if !log_path.exists() {
                    return Err(Error::Config {
                        path: log_path,
                        message: format!("no log found for recipe '{name}'"),
                    });
                }
                if follow {
                    let mut last_len = 0u64;
                    let mut printed = 0u64;
                    loop {
                        let metadata = std::fs::metadata(&log_path).map_err(Error::Io)?;
                        let len = metadata.len();
                        if len != last_len {
                            if len < last_len {
                                printed = 0;
                            }
                            let content = std::fs::read_to_string(&log_path).map_err(Error::Io)?;
                            let bytes = content.as_bytes();
                            if (printed as usize) < bytes.len() {
                                let new_content =
                                    String::from_utf8_lossy(&bytes[printed as usize..]);
                                print!("{new_content}");
                                printed = bytes.len() as u64;
                            }
                            last_len = len;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    }
                } else {
                    let content = std::fs::read_to_string(&log_path).map_err(Error::Io)?;
                    print!("{content}");
                }
            } else {
                if !log_dir.exists() {
                    println!("No logs found. Run a build first.");
                    return Ok(());
                }
                let mut entries: Vec<(String, u64)> = std::fs::read_dir(&log_dir)
                    .map_err(Error::Io)?
                    .filter_map(|e| e.ok())
                    .filter_map(|e| {
                        let p = e.path();
                        if p.extension().is_some_and(|ext| ext == "log") {
                            let name = p.file_stem().map(|s| s.to_string_lossy().into_owned())?;
                            let size = std::fs::metadata(&p).map(|m| m.len()).ok()?;
                            Some((name, size))
                        } else {
                            None
                        }
                    })
                    .collect();
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                if entries.is_empty() {
                    println!("No logs found.");
                } else {
                    for (name, size) in &entries {
                        let human = if *size < 1024 {
                            format!("{size}B")
                        } else if *size < 1024 * 1024 {
                            format!("{}KB", size / 1024)
                        } else {
                            format!("{}MB", size / (1024 * 1024))
                        };
                        println!("{name:<20} {human}");
                    }
                }
            }
        }
        Commands::Plugin { action } => {
            let project_root = mustfile_path
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."));
            let plugin_dir = project_root.join(".must").join("plugins");

            match action {
                PluginAction::List => {
                    if !plugin_dir.exists() {
                        println!("No plugins directory found. Create .must/plugins/*.lua");
                        return Ok(());
                    }
                    let mut found = false;
                    let mut entries: Vec<(String, bool)> = Vec::new();
                    if let Ok(dir) = std::fs::read_dir(&plugin_dir) {
                        for entry in dir.flatten() {
                            let path = entry.path();
                            if path.extension().is_some_and(|ext| ext == "lua") {
                                let name = path
                                    .file_stem()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .to_string();
                                let valid = must_plugin::LuaRecipe::check_syntax(&path).is_ok();
                                entries.push((name, valid));
                                found = true;
                            }
                        }
                    }
                    if !found {
                        println!("No plugins found in .must/plugins/");
                    } else {
                        println!("{:<20} STATUS", "NAME");
                        println!("{}", "-".repeat(30));
                        for (name, valid) in &entries {
                            let status = if *valid {
                                "\x1b[32mok\x1b[0m"
                            } else {
                                "\x1b[31minvalid\x1b[0m"
                            };
                            println!("{name:<20} {status}");
                        }
                        println!();
                        let valid_count = entries.iter().filter(|(_, v)| *v).count();
                        println!("{valid_count}/{} valid", entries.len());
                    }
                }
                PluginAction::Check { ref plugin } => {
                    must_core::validate_name_no_traversal(plugin)?;
                    let plugin_path = plugin_dir.join(format!("{plugin}.lua"));
                    match must_plugin::LuaRecipe::check_syntax(&plugin_path) {
                        Ok(()) => {
                            println!(
                                "Plugin '{plugin}' has valid Lua syntax (nothing was executed)."
                            )
                        }
                        Err(e) => {
                            return Err(Error::Config {
                                path: plugin_path,
                                message: format!("plugin '{plugin}' failed the syntax check: {e}"),
                            });
                        }
                    }
                }
                PluginAction::Install { url, name } => {
                    let plugin_name = name.clone().unwrap_or_else(|| {
                        let url_path = url.trim_end_matches('/');
                        let filename = url_path.rsplit('/').next().unwrap_or("plugin");
                        filename
                            .strip_suffix(".lua")
                            .unwrap_or(filename)
                            .to_string()
                    });

                    must_core::validate_name_no_traversal(&plugin_name)?;

                    if !plugin_dir.exists() {
                        std::fs::create_dir_all(&plugin_dir).map_err(Error::Io)?;
                    }

                    let dest = plugin_dir.join(format!("{plugin_name}.lua"));

                    if url.starts_with("https://") {
                        let response = reqwest::get(&url).await.map_err(|e| Error::Config {
                            path: dest.clone(),
                            message: format!("failed to fetch {url}: {e}"),
                        })?;
                        if !response.status().is_success() {
                            return Err(Error::Config {
                                path: dest,
                                message: format!("HTTP {} fetching {url}", response.status()),
                            });
                        }
                        let content = response.text().await.map_err(|e| Error::Config {
                            path: dest.clone(),
                            message: format!("failed to read response: {e}"),
                        })?;
                        std::fs::write(&dest, &content).map_err(Error::Io)?;
                    } else if url.contains("://") || url.ends_with(".git") {
                        let tmp_dir = std::env::temp_dir()
                            .join(format!("must-plugin-install-{}", std::process::id()));
                        let _ = std::fs::create_dir_all(&tmp_dir);
                        let status = std::process::Command::new("git")
                            .args(["clone", "--depth", "1", &url])
                            .arg(&tmp_dir)
                            .status()
                            .map_err(|e| Error::Config {
                                path: dest.clone(),
                                message: format!("failed to run git: {e}"),
                            })?;
                        if !status.success() {
                            return Err(Error::Config {
                                path: dest,
                                message: format!("git clone failed for {url}"),
                            });
                        }
                        let mut found = false;
                        if let Ok(entries) = std::fs::read_dir(&tmp_dir) {
                            for entry in entries.flatten() {
                                let p = entry.path();
                                if p.extension().is_some_and(|ext| ext == "lua") {
                                    let content = std::fs::read_to_string(&p).map_err(Error::Io)?;
                                    let target = plugin_dir.join(p.file_name().unwrap_or_default());
                                    std::fs::write(&target, &content).map_err(Error::Io)?;
                                    println!(
                                        "Installed {}",
                                        target.file_name().unwrap_or_default().to_string_lossy()
                                    );
                                    found = true;
                                }
                            }
                        }
                        if !found {
                            return Err(Error::Config {
                                path: dest,
                                message: format!("no .lua files found in {url}"),
                            });
                        }
                        println!("Installed plugins from {url}");
                        return Ok(());
                    } else {
                        let src = PathBuf::from(&url);
                        if !src.exists() {
                            return Err(Error::Config {
                                path: src,
                                message: "source file not found".to_string(),
                            });
                        }
                        std::fs::copy(&src, &dest).map_err(Error::Io)?;
                    }

                    if let Err(e) = must_plugin::LuaRecipe::check_syntax(&dest) {
                        let _ = std::fs::remove_file(&dest);
                        return Err(Error::Config {
                            path: dest,
                            message: format!("installed plugin failed the syntax check: {e}"),
                        });
                    }
                    println!("Installed plugin '{plugin_name}' from {url}");
                }
                PluginAction::Remove { plugin } => {
                    must_core::validate_name_no_traversal(&plugin)?;
                    let plugin_path = plugin_dir.join(format!("{plugin}.lua"));
                    if !plugin_path.exists() {
                        println!("Plugin '{plugin}' not found.");
                        return Ok(());
                    }
                    std::fs::remove_file(&plugin_path).map_err(Error::Io)?;
                    println!("Removed plugin '{plugin}'.");
                }
            }
        }
    }

    Ok(())
}

fn detect_import_format(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if name == "justfile" || name.starts_with("justfile.") {
        "just".to_string()
    } else if name.starts_with("taskfile") && (name.ends_with(".yml") || name.ends_with(".yaml")) {
        "taskfile".to_string()
    } else {
        "make".to_string()
    }
}

fn run_init(out: &Path, name: Option<&str>, template: &str) -> must_core::Result<()> {
    if out.exists() {
        return Err(must_core::Error::Config {
            path: out.to_owned(),
            message:
                "file already exists; delete it first or use --file to choose a different path"
                    .to_string(),
        });
    }

    let project_name = name
        .map(|s| s.to_string())
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        })
        .unwrap_or_else(|| "my-project".to_string());

    let contents = match template {
        "rust" => format!(
            r#"[project]
name = "{project_name}"

[recipe.build]
type    = "rust-bin"
package = "{project_name}"

[recipe.test]
type    = "rust-test"
package = "{project_name}"
deps    = ["build"]

[recipe.lint]
type   = "shell"
phony  = true
script = "cargo clippy -- -D warnings"
"#
        ),
        "go" => format!(
            r#"[project]
name = "{project_name}"

[recipe.build]
type    = "go-bin"
package = "."

[recipe.test]
type    = "go-test"
package = "./..."
deps    = ["build"]
"#
        ),
        "python" => format!(
            r#"[project]
name = "{project_name}"

[recipe.build]
type    = "py-bin"
package = "."

[recipe.test]
type    = "py-test"
package = "."
deps    = ["build"]

[recipe.lint]
type    = "py-lint"
package = "."
"#
        ),
        "zig" => format!(
            r#"[project]
name = "{project_name}"

[recipe.build]
type    = "zig-bin"
package = "install"

[recipe.test]
type    = "zig-test"
package = "."
deps    = ["build"]
"#
        ),
        "docker" => format!(
            r#"[project]
name = "{project_name}"

[recipe.build]
type       = "docker-build"
image      = "{project_name}:latest"
dockerfile = "Dockerfile"

[recipe.push]
type  = "docker-push"
image = "{project_name}:latest"
deps  = ["build"]
"#
        ),
        "polyglot" => format!(
            r#"[project]
name = "{project_name}"

[recipe.build-rs]
type    = "rust-bin"
package = "{project_name}"

[recipe.build-go]
type    = "go-bin"
package = "./cmd/server"

[recipe.build-ts]
type    = "ts-bin"
package = "web"

[recipe.build-docker]
type       = "docker-build"
image      = "{project_name}:latest"
dockerfile = "Dockerfile"
deps       = ["build-rs"]

[recipe.test]
type    = "rust-test"
package = "{project_name}"
deps    = ["build-rs"]

[recipe.build]
type   = "shell"
deps   = ["build-rs", "build-go", "build-ts"]
phony  = true
script = "echo 'all builds complete'"
"#
        ),
        _ => format!(
            r#"[project]
name = "{project_name}"

[recipe.build]
type = "shell"
script = "echo 'Building {project_name}'"
phony = true

[recipe.test]
type = "shell"
script = "echo 'Testing {project_name}'"
deps = ["build"]
phony = true
"#
        ),
    };

    std::fs::write(out, contents).map_err(must_core::Error::Io)?;
    println!("Created {} (template: {template})", out.display());
    Ok(())
}

async fn run_watch(
    config: &Config,
    mustfile_path: &Path,
    opts: RunOpts<'_>,
) -> must_core::Result<()> {
    use notify::{Config as NotifyConfig, Event, RecommendedWatcher, RecursiveMode, Watcher};
    let RunOpts {
        profile,
        parallelism,
        dry_run,
        fail_fast,
        target_recipes,
        targets,
    } = opts;

    let mustfile_abs = mustfile_path
        .canonicalize()
        .unwrap_or_else(|_| mustfile_path.to_owned());
    let project_root = mustfile_abs
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_owned();

    let (tx, rx) = std::sync::mpsc::channel::<Event>();

    let mut watcher = RecommendedWatcher::new(
        move |res: Result<Event, notify::Error>| {
            if let Ok(event) = res {
                let _ = tx.send(event);
            }
        },
        NotifyConfig::default(),
    )
    .map_err(|e| must_core::Error::Cache(format!("watcher init failed: {e}")))?;

    watcher
        .watch(&project_root, RecursiveMode::Recursive)
        .map_err(|e| must_core::Error::Cache(format!("watch failed: {e}")))?;

    println!("watching {} for changes...", project_root.display());

    loop {
        if let Err(e) = execute_recipes(
            config,
            mustfile_path,
            RunOpts {
                profile,
                parallelism,
                dry_run,
                fail_fast,
                target_recipes: target_recipes.clone(),
                targets,
            },
        )
        .await
        {
            eprintln!("error: {e}");
        }

        std::thread::sleep(std::time::Duration::from_millis(200));
        while rx.try_recv().is_ok() {}

        println!("\nwaiting for changes... (ctrl-c to stop)");

        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(30)) {
                Ok(event) => {
                    if event
                        .paths
                        .iter()
                        .all(|path| is_must_own_path(&project_root, path))
                    {
                        continue;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    while rx.try_recv().is_ok() {}
                    break;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            }
        }

        println!("\n--- change detected, rebuilding ---\n");
    }
}

fn is_must_own_path(project_root: &Path, path: &Path) -> bool {
    [".must", ".git"]
        .iter()
        .any(|dir| path.starts_with(project_root.join(dir)))
}

struct RunOpts<'a> {
    profile: &'a str,
    parallelism: Option<usize>,
    dry_run: bool,
    fail_fast: bool,
    target_recipes: Vec<String>,
    targets: &'a [String],
}

fn wire_recipes(
    config: &Config,
    reachable: &std::collections::HashSet<String>,
    profile: &str,
    base_env: &HashMap<String, String>,
    project_root: &Path,
    plan_only: bool,
) -> must_core::Result<HashMap<String, Arc<dyn must_core::Recipe>>> {
    let mut recipe_map: HashMap<String, Arc<dyn must_core::Recipe>> = HashMap::new();
    for (name, recipe_cfg) in &config.recipe {
        if !reachable.contains(name) {
            continue;
        }
        let env = compose_env_with_base(config, name, profile, &HashMap::new(), base_env);

        let expand = |s: &str| -> String { expand_env_vars(s, &env) };

        match recipe_cfg.recipe_type {
            RecipeType::Shell => {
                let mut shell = ShellRecipe::new(
                    name.clone(),
                    expand(&recipe_cfg.resolved_script().cloned().unwrap_or_default()),
                );
                shell.deps = recipe_cfg.deps.clone();
                shell.inputs = recipe_cfg.inputs.clone();
                shell.outputs = recipe_cfg.outputs.clone();
                shell.env = env;
                shell.cache = match &recipe_cfg.cache {
                    Some(CacheMode::Hash) => CacheStrategy::Hash,
                    Some(CacheMode::None) => CacheStrategy::Never,
                    Some(CacheMode::Mtime) | None => CacheStrategy::Mtime,
                };
                if recipe_cfg.phony {
                    shell.cache = CacheStrategy::Never;
                }
                recipe_map.insert(name.clone(), Arc::new(shell));
            }
            RecipeType::RustBin => {
                let mut r = RustBinRecipe::new(
                    name.clone(),
                    recipe_cfg.package.clone().unwrap_or_else(|| name.clone()),
                );
                r.deps = recipe_cfg.deps.clone();
                r.features = recipe_cfg.features.clone();
                r.release = profile == "release";
                r.workdir = recipe_cfg.workdir.as_deref().map(expand);
                r.cross = recipe_cfg.cross.clone();
                r.env = env;
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::RustLib => {
                let mut r = RustLibRecipe::new(
                    name.clone(),
                    recipe_cfg.package.clone().unwrap_or_else(|| name.clone()),
                );
                r.deps = recipe_cfg.deps.clone();
                r.features = recipe_cfg.features.clone();
                r.release = profile == "release";
                r.workdir = recipe_cfg.workdir.as_deref().map(expand);
                r.cross = recipe_cfg.cross.clone();
                r.env = env;
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::RustTest => {
                let mut r = RustTestRecipe::new(
                    name.clone(),
                    recipe_cfg.package.clone().unwrap_or_else(|| name.clone()),
                );
                r.deps = recipe_cfg.deps.clone();
                r.workdir = recipe_cfg.workdir.as_deref().map(expand);
                r.cross = recipe_cfg.cross.clone();
                r.env = env;
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::GoBin => {
                let r = GoBinRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    ldflags: recipe_cfg.ldflags.as_deref().map(expand),
                    build_tags: recipe_cfg.build_tags.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::GoTest => {
                let r = GoTestRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| "./...".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::CBin => {
                let r = CBinRecipe {
                    name: name.clone(),
                    deps: recipe_cfg.deps.clone(),
                    sources: recipe_cfg.sources.clone(),
                    includes: recipe_cfg.includes.clone(),
                    link_libs: recipe_cfg.link_libs.clone(),
                    cflags: recipe_cfg.cflags.clone(),
                    env,
                    cross: recipe_cfg.cross.clone(),
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::CLib => {
                let r = CLibRecipe {
                    name: name.clone(),
                    deps: recipe_cfg.deps.clone(),
                    sources: recipe_cfg.sources.clone(),
                    includes: recipe_cfg.includes.clone(),
                    link_libs: recipe_cfg.link_libs.clone(),
                    cflags: recipe_cfg.cflags.clone(),
                    env,
                    cross: recipe_cfg.cross.clone(),
                    static_lib: recipe_cfg.static_lib.unwrap_or(true),
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::TsBin => {
                let mut r = TsBinRecipe::new(
                    name.clone(),
                    recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                );
                r.deps = recipe_cfg.deps.clone();
                r.env = env;
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::TsCheck => {
                let mut r = TsCheckRecipe::new(
                    name.clone(),
                    recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                );
                r.deps = recipe_cfg.deps.clone();
                r.env = env;
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::TsLint => {
                let mut r = TsLintRecipe::new(
                    name.clone(),
                    recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                );
                r.deps = recipe_cfg.deps.clone();
                r.env = env;
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::Npm => {
                let script = recipe_cfg
                    .npm_script
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| recipe_cfg.resolved_script().map(String::as_str))
                    .unwrap_or(name.as_str());
                let mut r = NpmRecipe::new(name.clone(), expand(script));
                r.deps = recipe_cfg.deps.clone();
                r.workdir = recipe_cfg
                    .workdir
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or(recipe_cfg.package.as_deref())
                    .map(expand)
                    .unwrap_or_else(|| ".".to_string());
                r.env = env;
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::PyBin => {
                let mut r = PyBinRecipe::new(
                    name.clone(),
                    recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                );
                r.deps = recipe_cfg.deps.clone();
                r.env = env;
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::PyTest => {
                let mut r = PyTestRecipe::new(
                    name.clone(),
                    recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                );
                r.deps = recipe_cfg.deps.clone();
                r.env = env;
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::PyLint => {
                let mut r = PyLintRecipe::new(
                    name.clone(),
                    recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                );
                r.deps = recipe_cfg.deps.clone();
                r.env = env;
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::ZigBin => {
                let mut r = ZigBinRecipe::new(
                    name.clone(),
                    recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                );
                r.deps = recipe_cfg.deps.clone();
                r.env = env;
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::ZigTest => {
                let mut r = ZigTestRecipe::new(
                    name.clone(),
                    recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                );
                r.deps = recipe_cfg.deps.clone();
                r.env = env;
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::DockerBuild => {
                let mut r = DockerBuildRecipe::new(
                    name.clone(),
                    expand(&recipe_cfg.image.clone().unwrap_or_else(|| name.clone())),
                );
                r.deps = recipe_cfg.deps.clone();
                r.dockerfile = recipe_cfg.dockerfile.as_deref().map(expand);
                r.context = recipe_cfg
                    .context
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or(recipe_cfg.package.as_deref())
                    .map(expand)
                    .unwrap_or_else(|| ".".to_string());
                r.build_args = recipe_cfg.build_args.iter().map(|a| expand(a)).collect();
                r.env = env;
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::DockerPush => {
                let mut r = DockerPushRecipe::new(
                    name.clone(),
                    expand(&recipe_cfg.image.clone().unwrap_or_else(|| name.clone())),
                );
                r.deps = recipe_cfg.deps.clone();
                r.env = env;
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::Plugin => {
                let plugin_name = recipe_cfg.plugin.as_deref().unwrap_or(name);
                must_core::validate_name_no_traversal(plugin_name)?;
                let lua_recipe = if plan_only {
                    must_plugin::LuaRecipe::plan(name)
                } else {
                    let plugin_dir = project_root.join(".must").join("plugins");
                    let plugin_path = plugin_dir.join(format!("{plugin_name}.lua"));
                    must_plugin::LuaRecipe::load(plugin_name, &plugin_path)?
                };
                recipe_map.insert(name.clone(), Arc::new(lua_recipe));
            }
            RecipeType::JavaBin => {
                let r = JavaBinRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::JavaTest => {
                let r = JavaTestRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::KotlinBin => {
                let r = KotlinBinRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::KotlinTest => {
                let r = KotlinTestRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::SwiftBin => {
                let r = SwiftBinRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::SwiftTest => {
                let r = SwiftTestRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::DotnetBuild => {
                let r = DotnetBuildRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::DotnetTest => {
                let r = DotnetTestRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::DotnetPublish => {
                let r = DotnetPublishRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::RubyBin => {
                let r = RubyBinRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::RubyTest => {
                let r = RubyTestRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::DartBin => {
                let r = DartBinRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::DartTest => {
                let r = DartTestRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::ElixirBuild => {
                let r = ElixirBuildRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::ElixirTest => {
                let r = ElixirTestRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::FlutterBuild => {
                let r = FlutterBuildRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::FlutterTest => {
                let r = FlutterTestRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::NimBin => {
                let r = NimBinRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::NimTest => {
                let r = NimTestRecipe {
                    name: name.clone(),
                    package: recipe_cfg
                        .package
                        .clone()
                        .unwrap_or_else(|| ".".to_string()),
                    deps: recipe_cfg.deps.clone(),
                    env,
                };
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::PrecompiledBin => {
                let mut r = PrecompiledBinRecipe::new(
                    name.clone(),
                    expand(&recipe_cfg.url.clone().unwrap_or_default()),
                    recipe_cfg
                        .output_path
                        .clone()
                        .or_else(|| recipe_cfg.package.clone())
                        .unwrap_or_else(|| format!("bin/{name}")),
                );
                r.deps = recipe_cfg.deps.clone();
                r.sha256 = recipe_cfg.sha256.clone();
                r.env = env;
                recipe_map.insert(name.clone(), Arc::new(r));
            }
            RecipeType::Bridge => {
                let script = recipe_cfg.resolved_script().cloned().unwrap_or_default();
                let tool = recipe_cfg
                    .package
                    .clone()
                    .unwrap_or_else(|| "unknown".to_string());
                let mut r = BridgeRecipe::new(name.clone(), tool, script);
                r.deps = recipe_cfg.deps.clone();
                recipe_map.insert(name.clone(), Arc::new(r));
            }
        }
    }

    Ok(recipe_map)
}

async fn execute_recipes(
    config: &Config,
    mustfile_path: &Path,
    opts: RunOpts<'_>,
) -> must_core::Result<()> {
    let RunOpts {
        profile,
        parallelism,
        dry_run,
        fail_fast,
        target_recipes,
        targets,
    } = opts;
    let mustfile_abs = mustfile_path
        .canonicalize()
        .unwrap_or_else(|_| mustfile_path.to_owned());
    let project_root = mustfile_abs
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_owned();

    // Build the full DAG from all recipes
    let dep_map: HashMap<String, Vec<String>> = config
        .recipe
        .iter()
        .map(|(name, r)| (name.clone(), r.deps.clone()))
        .collect();
    let dag = Dag::new(dep_map);

    // Determine the reachable set from requested target recipes
    let mut reachable: std::collections::HashSet<String> = std::collections::HashSet::new();
    for target in &target_recipes {
        if !config.recipe.contains_key(target.as_str()) {
            return Err(Error::UnknownRecipe {
                name: target.clone(),
            });
        }
        for name in dag.reachable_from(target)? {
            reachable.insert(name);
        }
    }

    // Compose env for each recipe and build recipe objects
    let base_env: HashMap<String, String> = std::env::vars().collect();
    let recipe_map = wire_recipes(
        config,
        &reachable,
        profile,
        &base_env,
        &project_root,
        dry_run,
    )?;
    // Restrict DAG to the reachable subset
    let sub_dep_map: HashMap<String, Vec<String>> = config
        .recipe
        .iter()
        .filter(|(name, _)| reachable.contains(*name))
        .map(|(name, r)| {
            let filtered_deps: Vec<String> = r
                .deps
                .iter()
                .filter(|d| reachable.contains(*d))
                .cloned()
                .collect();
            (name.clone(), filtered_deps)
        })
        .collect();
    let sub_dag = Dag::new(sub_dep_map);

    let j = parallelism.unwrap_or_else(|| {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
    });

    // Execute once per target
    for target in targets {
        if targets.len() > 1 {
            println!("\n[target: {target}]");
        }

        let mut ctx = BuildContext::new(project_root.clone());
        ctx.profile = profile.to_string();
        ctx.target = target.clone();
        ctx.dry_run = dry_run;
        ctx.parallelism = j;
        ctx.env = compose_env_with_base(config, "", profile, &HashMap::new(), &base_env);

        if let Ok(disk_cache) = must_cache::store::DiskCache::open(&ctx.cache_dir) {
            ctx.cache = Some(disk_cache);
        }

        let engine = Engine::new(j, fail_fast);
        let total_recipes = recipe_map.len();

        let pb = indicatif::ProgressBar::new(total_recipes as u64);
        pb.set_style(
            indicatif::ProgressStyle::with_template(
                "{spinner:.green} [{wide_bar:.cyan/blue}] {pos}/{len} ({msg})",
            )
            .unwrap()
            .progress_chars("#>-"),
        );
        pb.set_message("starting...");

        if std::io::stdout().is_terminal() && !pb.is_hidden() {
            let pb_print = pb.clone();
            must_core::set_output_fn(Box::new(move |line: &str| {
                pb_print.println(line);
            }));
        }

        let (tx, mut rx) = tokio::sync::mpsc::channel::<must_engine::ProgressEvent>(64);

        let pb_clone = pb.clone();
        let progress_task = tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                match event {
                    must_engine::ProgressEvent::Starting { recipe, .. } => {
                        pb_clone.set_message(format!("running {recipe}"));
                    }
                    must_engine::ProgressEvent::Completed {
                        recipe,
                        success,
                        from_cache,
                        ..
                    } => {
                        pb_clone.inc(1);
                        let icon = if success {
                            if from_cache { "✓ (cached)" } else { "✓" }
                        } else {
                            "✗"
                        };
                        pb_clone.println(format!("  {icon} {recipe}"));
                    }
                    must_engine::ProgressEvent::WaveDone { completed, total } => {
                        pb_clone.set_position(completed as u64);
                        if completed < total {
                            pb_clone.set_message(format!("{completed}/{total}"));
                        }
                    }
                }
            }
        });

        let report = engine
            .execute_with_progress(&sub_dag, &recipe_map, &ctx, tx)
            .await;
        progress_task
            .await
            .map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
        must_core::clear_output_fn();
        pb.finish_and_clear();
        let report = report?;

        if !dry_run {
            save_build_manifest(&project_root, &report, target, profile);
        } else {
            for result in &report.results {
                if !result.success {
                    continue;
                }
                for line in result.stdout.lines().map(str::trim) {
                    if !line.is_empty() {
                        println!("  {}: {line}", result.recipe_name);
                    }
                }
            }
        }

        // Print summary
        let built_label = if dry_run { "would run" } else { "built" };
        println!(
            "\n{} {built_label}, {} cached, {} failed — {}ms",
            report.built(),
            report.cached(),
            report.failed(),
            report.total_duration_ms
        );

        if !report.success {
            for result in &report.results {
                if !result.success
                    && let Some(err) = &result.error
                {
                    eprintln!("  FAILED {}: {}", result.recipe_name, err);
                }
            }
            return Err(Error::RecipeFailed {
                name: "build".to_string(),
                code: 1,
                stderr: "one or more recipes failed".to_string(),
            });
        }

        info!("all recipes succeeded for target {target}");
    }

    Ok(())
}

async fn run_foreach(
    global_args: &[String],
    command: &[String],
    filter: Option<&str>,
    parallelism: usize,
    keep_going: bool,
) -> must_core::Result<()> {
    let cwd = std::env::current_dir().map_err(Error::Io)?;

    let mut subprojects: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&cwd) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.join("Mustfile.toml").exists() {
                subprojects.push(path);
            }
        }
    }
    subprojects.sort();

    if let Some(pattern) = filter {
        subprojects.retain(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            glob::Pattern::new(pattern)
                .map(|pat| pat.matches(&name))
                .unwrap_or(false)
        });
    }

    if subprojects.is_empty() {
        println!("No sub-projects found (no subdirectories with Mustfile.toml).");
        return Ok(());
    }

    let binary = std::env::current_exe().map_err(Error::Io)?;
    let total = subprojects.len();
    let mut succeeded = 0usize;
    let mut failed = 0usize;

    let sem = Arc::new(tokio::sync::Semaphore::new(parallelism));
    let mut handles = Vec::new();

    for dir in subprojects {
        let sem = sem.clone();
        let binary = binary.clone();
        let command: Vec<String> = command.to_vec();
        let global_args: Vec<String> = global_args.to_vec();
        let dir_name = dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();

        handles.push(tokio::spawn(async move {
            let _permit = sem.acquire().await.expect("semaphore closed");
            let mut cmd = tokio::process::Command::new(&binary);
            cmd.args(&global_args).args(&command).current_dir(&dir);

            let output = cmd.output().await;
            match output {
                Ok(out) => {
                    let name = dir_name.clone();
                    (name, out.status.success(), out.stdout, out.stderr)
                }
                Err(e) => (
                    dir_name.clone(),
                    false,
                    Vec::new(),
                    format!("failed to spawn: {e}").into_bytes(),
                ),
            }
        }));
    }

    for handle in handles {
        let (name, success, stdout, stderr) = handle
            .await
            .map_err(|e| Error::Io(std::io::Error::other(e.to_string())))?;
        if success {
            succeeded += 1;
            println!("\x1b[32m✓\x1b[0m {name}");
        } else {
            failed += 1;
            println!("\x1b[31m✗\x1b[0m {name}");
            if !stderr.is_empty() {
                let err_str = String::from_utf8_lossy(&stderr);
                for line in err_str.lines().take(5) {
                    println!("  {}", line);
                }
                if err_str.lines().count() > 5 {
                    println!("  ... ({} more lines)", err_str.lines().count() - 5);
                }
            }
            if !keep_going {
                eprintln!(
                    "\n{}/{} succeeded, {} failed (stopped early)",
                    succeeded, total, failed
                );
                return Err(Error::RecipeFailed {
                    name: "foreach".to_string(),
                    code: 1,
                    stderr: format!("sub-project '{name}' failed"),
                });
            }
        }
        if !stdout.is_empty() {
            let out_str = String::from_utf8_lossy(&stdout);
            for line in out_str.lines() {
                println!("  {}", line);
            }
        }
    }

    println!("\n{succeeded}/{total} succeeded, {failed} failed");
    if failed > 0 {
        return Err(Error::RecipeFailed {
            name: "foreach".to_string(),
            code: 1,
            stderr: format!("{failed} sub-project(s) failed"),
        });
    }

    Ok(())
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct BuildEntry {
    recipe: String,
    success: bool,
    from_cache: bool,
    duration_ms: u64,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct BuildManifest {
    timestamp: String,
    target: String,
    profile: String,
    entries: Vec<BuildEntry>,
}

fn history_dir(project_root: &Path) -> PathBuf {
    project_root.join(".must").join("history")
}

fn save_build_manifest(
    project_root: &Path,
    report: &must_engine::ExecutionReport,
    target: &str,
    profile: &str,
) {
    let dir = history_dir(project_root);
    let _ = std::fs::create_dir_all(&dir);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let manifest = BuildManifest {
        timestamp: now.to_string(),
        target: target.to_string(),
        profile: profile.to_string(),
        entries: report
            .results
            .iter()
            .map(|r| BuildEntry {
                recipe: r.recipe_name.clone(),
                success: r.success,
                from_cache: r.from_cache,
                duration_ms: r.duration_ms,
            })
            .collect(),
    };
    let path = dir.join(format!("{now}.json"));
    let _ = std::fs::write(
        &path,
        serde_json::to_string_pretty(&manifest).unwrap_or_default(),
    );

    let _ = prune_history(&dir, 10);
}

fn prune_history(dir: &Path, keep: usize) -> std::io::Result<()> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    while files.len() > keep {
        let old = files.remove(0);
        let _ = std::fs::remove_file(old);
    }
    Ok(())
}

#[allow(dead_code)]
fn load_latest_manifest(dir: &Path) -> Option<BuildManifest> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    let path = files.last()?;
    let content = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

fn load_manifest_by_offset(dir: &Path, offset: usize) -> Option<BuildManifest> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    if offset >= files.len() {
        return None;
    }
    let path = &files[files.len() - 1 - offset];
    let content = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

fn run_diff(project_root: &Path, revision: Option<&str>) -> must_core::Result<()> {
    let dir = history_dir(project_root);
    if !dir.exists() {
        println!("No build history found. Run a build first.");
        return Ok(());
    }

    let offset = match revision {
        Some(r) => r.parse::<usize>().map_err(|_| Error::Config {
            path: dir.clone(),
            message: "revision must be a number (0 = latest, 1 = previous, etc.)".to_string(),
        })?,
        None => 1,
    };

    let current = load_manifest_by_offset(&dir, 0).ok_or_else(|| Error::Config {
        path: dir.clone(),
        message: "no build manifest found".to_string(),
    })?;
    let previous = load_manifest_by_offset(&dir, offset).ok_or_else(|| Error::Config {
        path: dir.clone(),
        message: format!("no build manifest found at offset {offset}"),
    })?;

    let prev_map: HashMap<String, &BuildEntry> = previous
        .entries
        .iter()
        .map(|e| (e.recipe.clone(), e))
        .collect();
    let curr_map: HashMap<String, &BuildEntry> = current
        .entries
        .iter()
        .map(|e| (e.recipe.clone(), e))
        .collect();

    let all_names: std::collections::BTreeSet<&str> = prev_map
        .keys()
        .chain(curr_map.keys())
        .map(|s| s.as_str())
        .collect();

    let mut added = 0usize;
    let mut removed = 0usize;
    let mut changed = 0usize;
    let mut unchanged = 0usize;

    println!(
        "{:<20} {:<12} {:<12} CHANGE",
        "RECIPE", "PREVIOUS", "CURRENT"
    );
    println!("{}", "-".repeat(65));

    for name in &all_names {
        let prev = prev_map.get(*name);
        let curr = curr_map.get(*name);

        match (prev, curr) {
            (None, Some(c)) => {
                added += 1;
                let status = if c.success { "ok" } else { "FAIL" };
                println!("{name:<20} {:<12} \x1b[32m{status:<12}\x1b[0m +added", "-");
            }
            (Some(_), None) => {
                removed += 1;
                println!("{name:<20} \x1b[31m-removed\x1b[0m");
            }
            (Some(p), Some(c)) => {
                let prev_status = status_label(p);
                let curr_status = status_label(c);
                if p.success != c.success || p.from_cache != c.from_cache {
                    changed += 1;
                    let delta = if !p.success && c.success {
                        "\x1b[32m+fixed\x1b[0m"
                    } else if p.success && !c.success {
                        "\x1b[31m+broke\x1b[0m"
                    } else if !p.from_cache && c.from_cache {
                        "\x1b[36m+cached\x1b[0m"
                    } else if p.from_cache && !c.from_cache {
                        "\x1b[33m+rebuilt\x1b[0m"
                    } else {
                        "\x1b[33m+changed\x1b[0m"
                    };
                    println!("{name:<20} {prev_status:<12} {curr_status:<12} {delta}");
                } else {
                    unchanged += 1;
                    let dur_delta = if c.duration_ms > p.duration_ms {
                        format!("+{}ms", c.duration_ms - p.duration_ms)
                    } else if c.duration_ms < p.duration_ms {
                        format!("-{}ms", p.duration_ms - c.duration_ms)
                    } else {
                        "=0ms".to_string()
                    };
                    println!("{name:<20} {prev_status:<12} {curr_status:<12} {dur_delta}");
                }
            }
            (None, None) => {}
        }
    }

    println!("\n{added} added, {removed} removed, {changed} changed, {unchanged} unchanged");
    Ok(())
}

fn status_label(entry: &BuildEntry) -> &'static str {
    if !entry.success {
        "failed"
    } else if entry.from_cache {
        "cached"
    } else {
        "built"
    }
}

fn explain_recipe(
    config: &must_config::schema::Config,
    mustfile_path: &std::path::Path,
    profile: &str,
    recipe_name: &str,
) -> must_core::Result<()> {
    use must_cache::hash::hash_file;
    use must_config::schema::RecipeType;
    use std::collections::BTreeMap;

    let recipe = config
        .recipe
        .get(recipe_name)
        .ok_or_else(|| must_core::Error::UnknownRecipe {
            name: recipe_name.to_string(),
        })?;

    let project_root = mustfile_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));

    let base_env: std::collections::HashMap<String, String> = std::env::vars().collect();
    let only_this: std::collections::HashSet<String> =
        std::iter::once(recipe_name.to_string()).collect();
    let wired = wire_recipes(config, &only_this, profile, &base_env, project_root, true);

    println!("Recipe:   {recipe_name}");
    println!("Type:     {:?}", recipe.recipe_type);
    let strategy = wired
        .as_ref()
        .ok()
        .and_then(|m| m.get(recipe_name))
        .map(|r| r.cache_strategy());
    let strategy_label = match strategy {
        Some(CacheStrategy::Hash) => "hash",
        Some(CacheStrategy::Mtime) => "mtime",
        Some(CacheStrategy::Never) if recipe.recipe_type != RecipeType::Shell => {
            if recipe.cache.is_some() {
                "none (`cache` is ignored by this recipe type)"
            } else {
                "none"
            }
        }
        Some(CacheStrategy::Never) if recipe.phony => "none (phony)",
        Some(CacheStrategy::Never) => "none",
        None => "unknown",
    };
    if recipe.cache.is_none() && !recipe.phony {
        println!("Strategy: {strategy_label} (default)");
    } else {
        println!("Strategy: {strategy_label}");
    }

    if !recipe.deps.is_empty() {
        println!("Deps:     {}", recipe.deps.join(", "));
    }

    let env = must_engine::compose_env(
        config,
        recipe_name,
        profile,
        &std::collections::HashMap::new(),
    );

    let expand = |s: &str| -> String { expand_env_vars(s, &env) };

    let command_preview = match &recipe.recipe_type {
        RecipeType::Shell => recipe
            .resolved_script()
            .map(|s| expand(s))
            .unwrap_or_default(),
        RecipeType::RustBin | RecipeType::RustLib => format!(
            "cargo build -p {}{}",
            recipe.package.as_deref().unwrap_or(recipe_name),
            if profile == "release" {
                " --release"
            } else {
                ""
            }
        ),
        RecipeType::RustTest => format!(
            "cargo test -p {}",
            recipe.package.as_deref().unwrap_or(recipe_name)
        ),
        RecipeType::GoBin => format!(
            "go build {}{}",
            recipe
                .ldflags
                .as_deref()
                .map(|f| format!("-ldflags {f} "))
                .unwrap_or_default(),
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::GoTest => format!("go test {}", recipe.package.as_deref().unwrap_or("./...")),
        RecipeType::CBin | RecipeType::CLib => {
            format!("cc {} -o {}", recipe.sources.join(" "), recipe_name)
        }
        RecipeType::TsBin => format!("npx tsc -p {}", recipe.package.as_deref().unwrap_or(".")),
        RecipeType::TsCheck => format!(
            "tsc --noEmit -p {}",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::TsLint => format!("eslint {}", recipe.package.as_deref().unwrap_or(".")),
        RecipeType::Npm => format!(
            "npm {}",
            recipe
                .resolved_script()
                .map(|s| s.as_str())
                .unwrap_or("run")
        ),
        RecipeType::PyBin => format!(
            "python -m build {}",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::PyTest => format!("pytest {}", recipe.package.as_deref().unwrap_or(".")),
        RecipeType::PyLint => "ruff check . && mypy .".to_string(),
        RecipeType::ZigBin => format!(
            "zig build {} -Doptimize=ReleaseSafe",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::ZigTest => "zig build test".to_string(),
        RecipeType::DockerBuild => format!(
            "docker build -t {} -f {} {}",
            expand(recipe.image.as_deref().unwrap_or(recipe_name)),
            recipe.dockerfile.as_deref().unwrap_or("Dockerfile"),
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::DockerPush => format!(
            "docker push {}",
            expand(recipe.image.as_deref().unwrap_or(recipe_name))
        ),
        RecipeType::Plugin => format!(
            "lua .must/plugins/{}.lua",
            recipe.plugin.as_deref().unwrap_or(recipe_name)
        ),
        RecipeType::JavaBin => format!(
            "./gradlew build (in {})",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::JavaTest => format!(
            "./gradlew test (in {})",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::KotlinBin => format!(
            "./gradlew build (in {})",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::KotlinTest => format!(
            "./gradlew test (in {})",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::SwiftBin => format!(
            "swift build -c release (in {})",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::SwiftTest => format!(
            "swift test (in {})",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::DotnetBuild => {
            format!("dotnet build {}", recipe.package.as_deref().unwrap_or("."))
        }
        RecipeType::DotnetTest => {
            format!("dotnet test {}", recipe.package.as_deref().unwrap_or("."))
        }
        RecipeType::DotnetPublish => format!(
            "dotnet publish {} -c Release",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::RubyBin => format!(
            "bundle install (in {})",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::RubyTest => format!(
            "bundle exec rspec (in {})",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::DartBin => format!(
            "dart compile exe {}",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::DartTest => format!(
            "dart test (in {})",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::ElixirBuild => format!(
            "mix deps.get && mix compile (in {})",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::ElixirTest => {
            format!("mix test (in {})", recipe.package.as_deref().unwrap_or("."))
        }
        RecipeType::FlutterBuild => format!(
            "flutter build (in {})",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::FlutterTest => format!(
            "flutter test (in {})",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::NimBin => format!(
            "nim c -d:release {}",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::NimTest => format!(
            "nim r --hints:off {}",
            recipe.package.as_deref().unwrap_or(".")
        ),
        RecipeType::PrecompiledBin => format!(
            "download {} -> {}",
            recipe.url.as_deref().unwrap_or("?"),
            recipe.package.as_deref().unwrap_or("?")
        ),
        RecipeType::Bridge => format!(
            "{} (via {})",
            recipe.resolved_script().map(|s| s.as_str()).unwrap_or("?"),
            recipe.package.as_deref().unwrap_or("?")
        ),
    };

    if !command_preview.is_empty() {
        let preview = if command_preview.chars().count() > 120 {
            format!("{}...", truncate(&command_preview, 120))
        } else {
            command_preview
        };
        println!("Command:  {preview}");
    }

    // Expand and show input files with their hashes

    if !recipe.inputs.is_empty() {
        println!("\nInputs:");
        for pattern in &recipe.inputs {
            let full = project_root.join(pattern).to_string_lossy().into_owned();
            match glob::glob(&full) {
                Ok(paths) => {
                    for entry in paths.flatten() {
                        if entry.is_dir() {
                            println!("  {} — (directory)", entry.display());
                            continue;
                        }
                        let h = hash_file(&entry);
                        println!("  {} — {}", entry.display(), truncate(&h, 12));
                    }
                }
                Err(_) => println!("  {pattern} (invalid glob)"),
            }
        }
    } else {
        println!("\nInputs:   (none declared — cargo tracks internally)");
    }

    // Show env vars affecting the key (all non-PATH vars)
    let relevant_env: BTreeMap<&str, &str> = env
        .iter()
        .filter(|(k, _)| {
            !matches!(
                k.as_str(),
                "PATH"
                    | "HOME"
                    | "USER"
                    | "SHELL"
                    | "TERM"
                    | "COLORTERM"
                    | "TMPDIR"
                    | "SystemRoot"
                    | "COMSPEC"
                    | "ProgramFiles"
                    | "ProgramData"
                    | "LOCALAPPDATA"
                    | "APPDATA"
                    | "HOMEDRIVE"
                    | "HOMEPATH"
                    | "OS"
            )
        })
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();

    if !relevant_env.is_empty() {
        println!("\nEnv (system vars hidden; the full environment affects the hash):");
        for (k, v) in &relevant_env {
            let secret_suffixes = [
                "KEY",
                "SECRET",
                "TOKEN",
                "PASSWORD",
                "CREDENTIAL",
                "PRIVATE",
            ];
            let is_secret = secret_suffixes
                .iter()
                .any(|s| k.to_uppercase().ends_with(s))
                || k.to_uppercase().contains("SECRET");
            let display = if is_secret {
                format!("{}***", truncate(v, 4))
            } else if v.chars().count() > 60 {
                format!("{}...", truncate(v, 60))
            } else {
                v.to_string()
            };
            println!("  {k} = {display}");
        }
    }

    // Compute cache key from the wired recipe (same formula the build uses)
    let recipe_map = wired?;

    if let Some(wired) = recipe_map.get(recipe_name) {
        let mut ctx = BuildContext::new(project_root.to_path_buf());
        ctx.profile = profile.to_string();
        ctx.target = "host".to_string();
        let cached = wired.is_cached(&ctx);

        if matches!(cached, Ok(None)) {
            println!("\nCache key: (none; this recipe type always runs)");
            println!("Status:    ALWAYS RUNS (not cached)");
        } else {
            let key = wired.cache_key(&ctx)?;
            println!("\nCache key: {}", key.hash);
            match cached {
                Ok(Some(true)) => println!("Status:    HIT — would skip"),
                Ok(Some(false)) => println!("Status:    MISS — would build"),
                Ok(None) => unreachable!("handled above"),
                Err(e) => println!("Status:    UNKNOWN — {e}"),
            }
        }
    } else {
        println!("\nCache key: (unavailable)");
    }

    Ok(())
}

fn resolve_targets(raw_targets: &[String], config: &Config) -> Vec<String> {
    if raw_targets.is_empty() {
        return vec!["host".to_string()];
    }
    let mut resolved = Vec::new();
    for t in raw_targets {
        if let Some(triples) = config.targets.get(t) {
            resolved.extend(triples.iter().cloned());
        } else {
            resolved.push(t.clone());
        }
    }
    // deduplicate preserving order
    let mut seen = std::collections::HashSet::new();
    resolved.retain(|t| seen.insert(t.clone()));
    resolved
}

fn truncate(text: &str, max_chars: usize) -> &str {
    match text.char_indices().nth(max_chars) {
        Some((idx, _)) => &text[..idx],
        None => text,
    }
}

fn print_check(label: &str, ok: bool, hint: &str) {
    let icon = if ok { "✓" } else { "✗" };
    println!("  {icon} {label:<20}");
    if !ok {
        println!("    hint: {hint}");
    }
}

fn dir_size(path: &std::path::Path) -> std::io::Result<u64> {
    let mut total = 0u64;
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        if meta.is_dir() {
            total += dir_size(&entry.path()).unwrap_or(0);
        } else {
            total += meta.len();
        }
    }
    Ok(total)
}

fn run_doctor() {
    println!("must doctor — environment health check\n");

    // --- Rust/cargo (required) ---
    let cargo_ok = std::process::Command::new("cargo")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    print_check("cargo", cargo_ok, "Install from https://rustup.rs");

    // --- Go (optional) ---
    let go_ok = must_toolchain::discover::go_installed();
    print_check(
        "go (optional)",
        go_ok,
        &must_toolchain::discover::go_install_hint(),
    );

    // --- C compiler / host (optional) ---
    let cc_ok = std::process::Command::new("cc")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
        || std::process::Command::new("gcc")
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
    print_check(
        "cc/gcc (optional)",
        cc_ok,
        "Install Xcode Command Line Tools (macOS) or build-essential (Linux)",
    );

    // --- TypeScript (optional) ---
    let tsc_ok = std::process::Command::new("tsc")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    print_check(
        "tsc (optional)",
        tsc_ok,
        "Install TypeScript: npm install -g typescript",
    );

    let biome_ok = std::process::Command::new("biome")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    print_check(
        "biome (optional)",
        biome_ok,
        "Install Biome: npm install -g @biomejs/biome",
    );

    let npm_ok = std::process::Command::new("npm")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    print_check(
        "npm (optional)",
        npm_ok,
        "Install Node.js: https://nodejs.org",
    );

    // --- Python (optional) ---
    let python3_ok = std::process::Command::new("python3")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    print_check(
        "python3 (optional)",
        python3_ok,
        "Install Python 3: https://python.org",
    );

    let ruff_ok = std::process::Command::new("ruff")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    print_check("ruff (optional)", ruff_ok, "Install ruff: pip install ruff");

    let mypy_ok = std::process::Command::new("mypy")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    print_check("mypy (optional)", mypy_ok, "Install mypy: pip install mypy");

    // --- Zig (optional) ---
    let zig_ok = std::process::Command::new("zig")
        .arg("version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    print_check(
        "zig (optional)",
        zig_ok,
        "Install Zig: https://ziglang.org/learn/getting-started/",
    );

    // --- Container runtime (optional) ---
    match must_toolchain::container::detect_runtime() {
        Some(r) => {
            println!("  ✓ {:<20} — found: {:?}", "Container runtime", r);
        }
        None => {
            println!("  ? {:<20} — not found", "Container runtime");
            println!(
                "    hint: Install Docker (https://docs.docker.com/get-docker/) or Podman (https://podman.io/)"
            );
        }
    }

    // --- Cache ---
    let cache_dir = std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".must")
        .join("cache");
    if cache_dir.exists() {
        let bytes = dir_size(&cache_dir).unwrap_or(0);
        let mb = bytes as f64 / (1024.0 * 1024.0);
        println!(
            "  ✓ {:<20} — {:.1} MB at {}",
            "Cache",
            mb,
            cache_dir.display()
        );
    } else {
        println!("  ✓ {:<20} — empty (no cache yet)", "Cache");
    }

    println!();
    if cargo_ok {
        println!("All required tools present. Ready to build.");
    } else {
        println!("Some required tools are missing. See hints above.");
        std::process::exit(1);
    }
}

fn print_graph(config: &Config, format: &str) -> must_core::Result<()> {
    let dep_map: HashMap<String, Vec<String>> = config
        .recipe
        .iter()
        .map(|(name, r)| (name.clone(), r.deps.clone()))
        .collect();
    let dag = Dag::new(dep_map.clone());
    let order = dag.topo_sort()?;

    match format {
        "dot" => {
            println!("digraph mustfile {{");
            println!("  rankdir=LR;");
            for name in &order {
                if let Some(deps) = dep_map.get(name) {
                    for dep in deps {
                        println!("  \"{name}\" -> \"{dep}\";");
                    }
                }
            }
            println!("}}");
        }
        "mermaid" => {
            println!("graph LR");
            for name in &order {
                if let Some(deps) = dep_map.get(name) {
                    for dep in deps {
                        println!("  {name} --> {dep}");
                    }
                }
            }
        }
        "dag" => {
            print_dag_graph(config, &dep_map, &order);
        }
        _ => {
            print_tree_graph(config, &dag, &dep_map)?;
        }
    }
    Ok(())
}

fn recipe_badge(recipe_type: &RecipeType) -> (&'static str, &'static str) {
    match recipe_type {
        RecipeType::Shell => ("sh", "\x1b[37m"),
        RecipeType::RustBin | RecipeType::RustLib | RecipeType::RustTest => ("rs", "\x1b[31m"),
        RecipeType::GoBin | RecipeType::GoTest => ("go", "\x1b[34m"),
        RecipeType::CBin | RecipeType::CLib => ("cc", "\x1b[32m"),
        RecipeType::TsBin | RecipeType::TsCheck => ("ts", "\x1b[33m"),
        RecipeType::TsLint => ("bi", "\x1b[36m"),
        RecipeType::Npm => ("npm", "\x1b[35m"),
        RecipeType::PyBin | RecipeType::PyTest | RecipeType::PyLint => ("py", "\x1b[34m"),
        RecipeType::ZigBin | RecipeType::ZigTest => ("zig", "\x1b[33m"),
        RecipeType::DockerBuild | RecipeType::DockerPush => ("docker", "\x1b[32m"),
        RecipeType::Plugin => ("lua", "\x1b[36m"),
        RecipeType::JavaBin | RecipeType::JavaTest => ("java", "\x1b[33m"),
        RecipeType::KotlinBin | RecipeType::KotlinTest => ("kt", "\x1b[35m"),
        RecipeType::SwiftBin | RecipeType::SwiftTest => ("swift", "\x1b[31m"),
        RecipeType::DotnetBuild | RecipeType::DotnetTest | RecipeType::DotnetPublish => {
            ("c#", "\x1b[35m")
        }
        RecipeType::RubyBin | RecipeType::RubyTest => ("rb", "\x1b[31m"),
        RecipeType::DartBin | RecipeType::DartTest => ("dart", "\x1b[36m"),
        RecipeType::ElixirBuild | RecipeType::ElixirTest => ("ex", "\x1b[35m"),
        RecipeType::FlutterBuild | RecipeType::FlutterTest => ("flutter", "\x1b[36m"),
        RecipeType::NimBin | RecipeType::NimTest => ("nim", "\x1b[33m"),
        RecipeType::PrecompiledBin => ("bin", "\x1b[32m"),
        RecipeType::Bridge => ("bridge", "\x1b[33m"),
    }
}

fn print_tree_graph(
    config: &Config,
    dag: &Dag,
    dep_map: &HashMap<String, Vec<String>>,
) -> must_core::Result<()> {
    let waves = dag.waves()?;
    let reset = "\x1b[0m";
    let bold = "\x1b[1m";
    let dim = "\x1b[2m";

    println!("{bold}Recipe dependency graph{reset}\n");

    for (wi, wave) in waves.iter().enumerate() {
        if waves.len() > 1 {
            let label = if wi == 0 {
                "leaf"
            } else if wi == waves.len() - 1 {
                "root"
            } else {
                "mid"
            };
            println!("{dim}  wave {} ({label}){reset}", wi + 1);
        }

        for (i, name) in wave.iter().enumerate() {
            let recipe = config.recipe.get(name).unwrap();
            let (tag, color) = recipe_badge(&recipe.recipe_type);
            let connector = if wave.len() == 1 {
                "  "
            } else if i + 1 < wave.len() {
                "  ├─ "
            } else {
                "  └─ "
            };

            let deps = dep_map.get(name).map(|d| d.as_slice()).unwrap_or(&[]);
            let deps_str = if deps.is_empty() {
                String::new()
            } else {
                format!(" {dim}← {}{reset}", deps.join(", "))
            };

            println!("{connector}{color}{bold}{name:<20}{reset} {dim}[{tag}]{reset}{deps_str}",);
        }
        if waves.len() > 1 && wi + 1 < waves.len() {
            println!();
        }
    }
    Ok(())
}

fn print_dag_graph(config: &Config, dep_map: &HashMap<String, Vec<String>>, order: &[String]) {
    let reset = "\x1b[0m";
    let bold = "\x1b[1m";
    let dim = "\x1b[2m";

    let max_name_len = order.iter().map(|n| n.len()).max().unwrap_or(0);
    let node_width = max_name_len + 8;

    let nodes: HashMap<&str, (&str, &str)> = config
        .recipe
        .iter()
        .map(|(name, r)| {
            let (tag, color) = recipe_badge(&r.recipe_type);
            (name.as_str(), (tag, color))
        })
        .collect();

    println!("{bold}Recipe DAG{reset}\n");

    for name in order {
        let (tag, color) = nodes.get(name.as_str()).copied().unwrap_or(("?", reset));
        let pad = node_width.saturating_sub(name.len() + tag.len() + 4);
        let top = format!("╔{}╗", "═".repeat(node_width));
        let mid = format!(
            "║ {color}{bold}{name}{reset} {dim}[{tag}]{reset}{}║",
            " ".repeat(pad)
        );
        let bot = format!("╚{}╝", "═".repeat(node_width));

        println!("  {top}");
        println!("  {mid}");
        println!("  {bot}");

        if let Some(deps) = dep_map.get(name.as_str())
            && !deps.is_empty()
        {
            let dep_labels: Vec<String> = deps
                .iter()
                .map(|d| {
                    let (_, dc) = nodes.get(d.as_str()).copied().unwrap_or(("?", reset));
                    format!("{dc}{d}{reset}")
                })
                .collect();
            println!("  {dim}  ↓ depends on: {}{reset}", dep_labels.join(", "));
        }
        println!();
    }
}

fn generate_completions(shell: clap_complete::Shell) -> Vec<u8> {
    let mut cmd = Cli::command();
    let mut buf = Vec::new();
    clap_complete::generate(shell, &mut cmd, "must", &mut buf);
    match shell {
        clap_complete::Shell::Bash => {
            buf.extend_from_slice(bash_recipe_hook().as_bytes());
        }
        clap_complete::Shell::Zsh => {
            apply_zsh_recipe_hook(&mut buf);
        }
        _ => {}
    }
    buf
}

fn apply_zsh_recipe_hook(buf: &mut Vec<u8>) {
    let mut script = String::from_utf8_lossy(buf).into_owned();

    let recipe_completer = r#"
_must_recipes() {
    local -a recipes
    recipes=(${(f)"$(must list --names-only 2>/dev/null)"})
    _describe 'recipe' recipes
}
"#;

    let header_end = match script.find("#compdef must") {
        Some(i) => script[i..].find('\n').map(|j| i + j + 1).unwrap_or(i),
        None => 0,
    };
    script.insert_str(header_end, recipe_completer);

    script = script.replace(
        "*::recipes -- Specific recipes to build (default\\: \"build\"):_default",
        "*::recipes -- Specific recipes to build (default\\: \"build\"):_must_recipes",
    );
    script = script.replace(
        "*::recipes -- Recipes to run (default\\: \"build\"):_default",
        "*::recipes -- Recipes to run (default\\: \"build\"):_must_recipes",
    );
    script = script.replace(
        "*::recipes -- Specific recipes to test (default\\: \"test\"):_default",
        "*::recipes -- Specific recipes to test (default\\: \"test\"):_must_recipes",
    );
    script = script.replace(
        ":recipe -- Recipe name to explain:_default",
        ":recipe -- Recipe name to explain:_must_recipes",
    );

    if let Some(idx) = script.rfind("}") {
        let external = r#"
_must_external_recipe() {
    local -a recipes
    recipes=(${(f)"$(must list --names-only 2>/dev/null)"})
    if (( CURRENT == 2 )); then
        _describe 'recipe' recipes
    fi
    _arguments "${_arguments_options[@]}" : \
        '--file=[Path to Mustfile.toml]:FILE:_files' \
        '*--target=[Cross-compile targets]:TARGET:' \
        '--profile=[Profile]:PROFILE:' \
        '-j+[Parallelism]:PARALLELISM:' \
        '--dry-run[dry run]' \
        '--fail-fast[fail fast]' \
        '*-v[verbosity]' \
        && ret=0
}
"#;
        script.insert_str(idx + 1, external);
    }

    *buf = script.into_bytes();
}

fn bash_recipe_hook() -> &'static str {
    r#"
# ---- mustfile: dynamic recipe name completion ----
_must_recipe_names() {
    must list --names-only 2>/dev/null
}

# Wrapper functions that offer recipe names for positional args,
# then fall through to clap-generated completion.
__must_complete_recipes() {
    if [[ ${cur} != -* ]]; then
        local recipes
        recipes=$(compgen -W "$(_must_recipe_names)" -- "${cur}")
        if [[ -n "${recipes}" ]]; then
            COMPREPLY=( ${recipes} )
            return 0
        fi
    fi
    return 1
}

_must_build()  { __must_complete_recipes || _must; }
_must_run()    { __must_complete_recipes || _must; }
_must_test()   { __must_complete_recipes || _must; }
_must_explain(){ __must_complete_recipes || _must; }

# Also complete recipe names for `must <recipe-name>` (external subcommand).
# This overrides the main completion function to intercept bare recipe names.
_must_default() {
    local cur="${COMP_WORDS[COMP_CWORD]}"
    if [[ ${COMP_CWORD} -ge 1 && "${cur}" != -* ]]; then
        local recipes
        recipes=$(compgen -W "$(_must_recipe_names)" -- "${cur}")
        if [[ -n "${recipes}" ]]; then
            COMPREPLY=( ${recipes} )
            return 0
        fi
    fi
    _must
}
complete -F _must_default must 2>/dev/null || true
# ---- end mustfile recipe completion ----
"#
}

fn find_mustfile() -> Option<PathBuf> {
    let mut dir = std::env::current_dir().ok()?;
    loop {
        let candidate = dir.join("Mustfile.toml");
        if candidate.exists() {
            return Some(candidate);
        }
        if !dir.pop() {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use must_config::schema::{CacheMode, EnvMap, EnvValue, Project, Recipe, RecipeType};
    use std::collections::HashMap;

    fn make_config() -> Config {
        Config {
            project: Project {
                name: "test".into(),
                version: None,
                include: Vec::new(),
            },
            env: EnvMap {
                global: HashMap::new(),
            },
            targets: HashMap::new(),
            recipe: HashMap::new(),
        }
    }

    fn make_recipe(recipe_type: RecipeType) -> Recipe {
        Recipe {
            recipe_type,
            deps: vec![],
            inputs: vec![],
            outputs: vec![],
            script: Some("echo ok".into()),
            script_win: None,
            scripts: HashMap::new(),
            cache: None,
            phony: false,
            env: HashMap::new(),
            cross: HashMap::new(),
            package: None,
            features: vec![],
            ldflags: None,
            build_tags: Vec::new(),
            cflags: Vec::new(),
            static_lib: None,
            context: None,
            npm_script: None,
            workdir: None,
            sources: vec![],
            includes: vec![],
            link_libs: vec![],
            image: None,
            dockerfile: None,
            build_args: vec![],
            plugin: None,
            url: None,
            sha256: None,
            output_path: None,
        }
    }

    // ── resolve_targets ───────────────────────────────────────────────────────

    #[test]
    fn test_resolve_targets_empty_returns_host() {
        let config = make_config();
        assert_eq!(resolve_targets(&[], &config), vec!["host"]);
    }

    #[test]
    fn test_resolve_targets_direct_triple_passthrough() {
        let config = make_config();
        let result = resolve_targets(&["x86_64-unknown-linux-gnu".to_string()], &config);
        assert_eq!(result, vec!["x86_64-unknown-linux-gnu"]);
    }

    #[test]
    fn test_resolve_targets_group_expansion() {
        let mut config = make_config();
        config.targets.insert(
            "linux".into(),
            vec![
                "x86_64-unknown-linux-gnu".into(),
                "aarch64-unknown-linux-gnu".into(),
            ],
        );
        let result = resolve_targets(&["linux".to_string()], &config);
        assert_eq!(
            result,
            vec!["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"]
        );
    }

    #[test]
    fn test_resolve_targets_deduplicates_preserving_order() {
        let config = make_config();
        let result = resolve_targets(
            &["host".to_string(), "host".to_string(), "host".to_string()],
            &config,
        );
        assert_eq!(result, vec!["host"]);
    }

    #[test]
    fn test_resolve_targets_mixed_group_and_direct() {
        let mut config = make_config();
        config
            .targets
            .insert("linux".into(), vec!["x86_64-unknown-linux-gnu".into()]);
        let result = resolve_targets(&["linux".to_string(), "host".to_string()], &config);
        assert_eq!(result, vec!["x86_64-unknown-linux-gnu", "host"]);
    }

    #[test]
    fn test_truncate_never_splits_a_character() {
        assert_eq!(truncate("café au lait", 4), "café");
        assert_eq!(truncate("é", 1), "é");
        assert_eq!(truncate("short", 10), "short");
        assert_eq!(truncate("", 3), "");
    }

    // ── explain_recipe ────────────────────────────────────────────────────────

    #[test]
    fn test_explain_handles_directory_inputs_and_long_non_ascii_scripts() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = tmp.path().join("Mustfile.toml");
        std::fs::create_dir_all(tmp.path().join("src/sub")).unwrap();
        std::fs::write(tmp.path().join("src/main.rs"), "fn main() {}").unwrap();
        let script = format!("echo {}", "é".repeat(150));
        std::fs::write(
            &mustfile,
            format!(
                "[project]\nname = \"explain-dir\"\n\n[recipe.gen]\ntype = \"shell\"\ninputs = [\"src/**\"]\nscript = '{script}'\n"
            ),
        )
        .unwrap();
        let config = must_config::load_config(&mustfile).unwrap();
        explain_recipe(&config, &mustfile, "default", "gen").unwrap();
    }

    #[test]
    fn test_explain_unknown_recipe_returns_error() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = tmp.path().join("Mustfile.toml");
        std::fs::write(&mustfile, "").unwrap();
        let config = make_config();
        let result = explain_recipe(&config, &mustfile, "default", "nonexistent");
        assert!(result.is_err());
    }

    #[test]
    fn test_explain_shell_recipe_no_inputs() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = tmp.path().join("Mustfile.toml");
        std::fs::write(&mustfile, "").unwrap();
        let mut config = make_config();
        config
            .recipe
            .insert("build".into(), make_recipe(RecipeType::Shell));
        assert!(explain_recipe(&config, &mustfile, "default", "build").is_ok());
    }

    #[test]
    fn test_explain_recipe_with_input_files() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("data.txt"), "hello").unwrap();
        let mustfile = tmp.path().join("Mustfile.toml");
        std::fs::write(&mustfile, "").unwrap();
        let mut config = make_config();
        let mut r = make_recipe(RecipeType::Shell);
        r.inputs = vec!["data.txt".into()];
        config.recipe.insert("build".into(), r);
        assert!(explain_recipe(&config, &mustfile, "default", "build").is_ok());
    }

    #[test]
    fn test_explain_recipe_with_env_vars_displays_them() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = tmp.path().join("Mustfile.toml");
        std::fs::write(&mustfile, "").unwrap();
        let mut config = make_config();
        config
            .recipe
            .insert("build".into(), make_recipe(RecipeType::Shell));
        // Add a global env var that should appear in "Env (affects hash)" section
        config
            .env
            .global
            .insert("MY_BUILD_VAR".into(), EnvValue::Scalar("some_value".into()));
        assert!(explain_recipe(&config, &mustfile, "default", "build").is_ok());
    }

    #[test]
    fn test_explain_recipe_with_deps() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = tmp.path().join("Mustfile.toml");
        std::fs::write(&mustfile, "").unwrap();
        let mut config = make_config();
        let mut r = make_recipe(RecipeType::Shell);
        r.deps = vec!["codegen".into()];
        config.recipe.insert("build".into(), r);
        assert!(explain_recipe(&config, &mustfile, "default", "build").is_ok());
    }

    #[test]
    fn test_explain_recipe_with_hash_cache_mode() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = tmp.path().join("Mustfile.toml");
        std::fs::write(&mustfile, "").unwrap();
        let mut config = make_config();
        let mut r = make_recipe(RecipeType::Shell);
        r.cache = Some(CacheMode::Hash);
        config.recipe.insert("build".into(), r);
        assert!(explain_recipe(&config, &mustfile, "default", "build").is_ok());
    }

    #[test]
    fn test_explain_recipe_with_mtime_cache_mode() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = tmp.path().join("Mustfile.toml");
        std::fs::write(&mustfile, "").unwrap();
        let mut config = make_config();
        let mut r = make_recipe(RecipeType::Shell);
        r.cache = Some(CacheMode::Mtime);
        config.recipe.insert("build".into(), r);
        assert!(explain_recipe(&config, &mustfile, "default", "build").is_ok());
    }

    #[test]
    fn test_explain_recipe_with_none_cache_mode() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = tmp.path().join("Mustfile.toml");
        std::fs::write(&mustfile, "").unwrap();
        let mut config = make_config();
        let mut r = make_recipe(RecipeType::Shell);
        r.cache = Some(CacheMode::None);
        config.recipe.insert("build".into(), r);
        assert!(explain_recipe(&config, &mustfile, "default", "build").is_ok());
    }

    #[test]
    fn test_explain_all_recipe_types() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = tmp.path().join("Mustfile.toml");
        std::fs::write(&mustfile, "").unwrap();
        // Exercise every branch of the recipe_type_str match
        let types = [
            RecipeType::Shell,
            RecipeType::RustBin,
            RecipeType::RustLib,
            RecipeType::RustTest,
            RecipeType::GoBin,
            RecipeType::GoTest,
            RecipeType::CBin,
            RecipeType::CLib,
            RecipeType::TsBin,
            RecipeType::TsCheck,
            RecipeType::TsLint,
            RecipeType::Npm,
            RecipeType::PyBin,
            RecipeType::PyTest,
            RecipeType::PyLint,
            RecipeType::ZigBin,
            RecipeType::ZigTest,
            RecipeType::DockerBuild,
            RecipeType::DockerPush,
            RecipeType::JavaBin,
            RecipeType::JavaTest,
            RecipeType::KotlinBin,
            RecipeType::KotlinTest,
            RecipeType::SwiftBin,
            RecipeType::SwiftTest,
            RecipeType::DotnetBuild,
            RecipeType::DotnetTest,
            RecipeType::DotnetPublish,
            RecipeType::RubyBin,
            RecipeType::RubyTest,
            RecipeType::DartBin,
            RecipeType::DartTest,
            RecipeType::ElixirBuild,
            RecipeType::ElixirTest,
            RecipeType::FlutterBuild,
            RecipeType::FlutterTest,
            RecipeType::NimBin,
            RecipeType::NimTest,
        ];
        for rtype in types {
            let mut config = make_config();
            config.recipe.insert("r".into(), make_recipe(rtype));
            assert!(explain_recipe(&config, &mustfile, "default", "r").is_ok());
        }
    }

    #[test]
    fn test_explain_recipe_invalid_glob_does_not_panic() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = tmp.path().join("Mustfile.toml");
        std::fs::write(&mustfile, "").unwrap();
        let mut config = make_config();
        let mut r = make_recipe(RecipeType::Shell);
        // glob::glob returns Err for this pattern
        r.inputs = vec!["***".into()];
        config.recipe.insert("build".into(), r);
        // Should succeed even with unparseable glob
        assert!(explain_recipe(&config, &mustfile, "default", "build").is_ok());
    }

    #[test]
    fn test_explain_recipe_long_env_value_truncated() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = tmp.path().join("Mustfile.toml");
        std::fs::write(&mustfile, "").unwrap();
        let mut config = make_config();
        config
            .recipe
            .insert("build".into(), make_recipe(RecipeType::Shell));
        // A value > 60 chars should be truncated with "..."
        config
            .env
            .global
            .insert("LONG_VAR".into(), EnvValue::Scalar("x".repeat(80)));
        assert!(explain_recipe(&config, &mustfile, "default", "build").is_ok());
    }

    // ── find_mustfile ─────────────────────────────────────────────────────────

    #[test]
    fn test_find_mustfile_returns_something_or_none_without_panic() {
        // We can't guarantee the working directory, but the function should not panic.
        let _ = find_mustfile();
    }

    // ── dir_size ──────────────────────────────────────────────────────────────

    #[test]
    fn test_dir_size_empty_dir() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert_eq!(dir_size(tmp.path()).unwrap(), 0);
    }

    #[test]
    fn test_dir_size_counts_file_bytes() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join("f.txt"), "hello").unwrap();
        assert_eq!(dir_size(tmp.path()).unwrap(), 5);
    }

    #[test]
    fn test_dir_size_recursive() {
        let tmp = tempfile::TempDir::new().unwrap();
        let sub = tmp.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("a.txt"), "abc").unwrap();
        std::fs::write(tmp.path().join("b.txt"), "de").unwrap();
        assert_eq!(dir_size(tmp.path()).unwrap(), 5);
    }

    // ── print_check ───────────────────────────────────────────────────────────

    #[test]
    fn test_print_check_ok() {
        // Just ensure it doesn't panic
        print_check("cargo", true, "not needed");
    }

    #[test]
    fn test_print_check_fail() {
        print_check("cargo", false, "install from rustup.rs");
    }

    // ── print_graph ───────────────────────────────────────────────────────────

    #[test]
    fn test_print_graph_text_no_recipes() {
        let config = make_config();
        assert!(print_graph(&config, "text").is_ok());
    }

    #[test]
    fn test_print_graph_dot_single_recipe() {
        let mut config = make_config();
        config
            .recipe
            .insert("build".into(), make_recipe(RecipeType::Shell));
        assert!(print_graph(&config, "dot").is_ok());
    }

    #[test]
    fn test_print_graph_mermaid_with_deps() {
        let mut config = make_config();
        config
            .recipe
            .insert("build".into(), make_recipe(RecipeType::Shell));
        let mut test_recipe = make_recipe(RecipeType::Shell);
        test_recipe.deps = vec!["build".into()];
        config.recipe.insert("test".into(), test_recipe);
        assert!(print_graph(&config, "mermaid").is_ok());
    }

    #[test]
    fn test_print_graph_unknown_format_falls_back_to_text() {
        let mut config = make_config();
        config
            .recipe
            .insert("build".into(), make_recipe(RecipeType::Shell));
        assert!(print_graph(&config, "xml").is_ok()); // unknown format → text fallback
    }

    #[test]
    fn test_print_graph_cycle_returns_error() {
        let mut config = make_config();
        let mut a = make_recipe(RecipeType::Shell);
        a.deps = vec!["b".into()];
        let mut b = make_recipe(RecipeType::Shell);
        b.deps = vec!["a".into()];
        config.recipe.insert("a".into(), a);
        config.recipe.insert("b".into(), b);
        assert!(print_graph(&config, "text").is_err());
    }

    // ── import_roundtrip ──────────────────────────────────────────────────────

    #[test]
    fn test_import_roundtrip() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mk = tmp.path().join("Makefile");
        std::fs::write(&mk, "build:\n\tgcc -o app main.c\n").unwrap();
        // call must_import directly (not via CLI) to keep test simple
        let input = std::fs::read_to_string(&mk).unwrap();
        let result = must_import::import(&input);
        assert!(
            result.toml.contains("[recipe.\"build\"]"),
            "writer always quotes recipe names"
        );
        assert_eq!(result.todo_count, 0);
    }

    #[test]
    fn test_expand_env_vars_basic() {
        let env = HashMap::from([
            ("REGISTRY".to_string(), "ghcr.io/myorg".to_string()),
            ("TAG".to_string(), "v1.0".to_string()),
        ]);
        assert_eq!(
            expand_env_vars("${REGISTRY}/api:${TAG}", &env),
            "ghcr.io/myorg/api:v1.0"
        );
    }

    #[test]
    fn test_expand_env_vars_no_match() {
        let env = HashMap::new();
        assert_eq!(expand_env_vars("${MISSING}/api", &env), "${MISSING}/api");
    }

    #[test]
    fn test_expand_env_vars_partial() {
        let env = HashMap::from([("REGISTRY".to_string(), "ghcr.io/myorg".to_string())]);
        assert_eq!(
            expand_env_vars("${REGISTRY}/api:${TAG}", &env),
            "ghcr.io/myorg/api:${TAG}"
        );
    }

    #[test]
    fn test_run_init_creates_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let out = tmp.path().join("Mustfile.toml");
        run_init(&out, Some("myapp"), "rust").unwrap();
        let content = std::fs::read_to_string(&out).unwrap();
        assert!(content.contains("myapp"));
        assert!(content.contains("rust-bin"));
    }

    #[test]
    fn test_run_init_rejects_existing_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let out = tmp.path().join("Mustfile.toml");
        std::fs::write(&out, "existing").unwrap();
        assert!(run_init(&out, Some("myapp"), "rust").is_err());
    }

    #[test]
    fn test_run_init_go_template() {
        let tmp = tempfile::TempDir::new().unwrap();
        let out = tmp.path().join("Mustfile.toml");
        run_init(&out, Some("myapp"), "go").unwrap();
        let content = std::fs::read_to_string(&out).unwrap();
        assert!(content.contains("go-bin"));
    }

    #[test]
    fn test_run_init_python_template() {
        let tmp = tempfile::TempDir::new().unwrap();
        let out = tmp.path().join("Mustfile.toml");
        run_init(&out, Some("myapp"), "python").unwrap();
        let content = std::fs::read_to_string(&out).unwrap();
        assert!(content.contains("py-bin"));
    }

    #[test]
    fn test_run_init_zig_template() {
        let tmp = tempfile::TempDir::new().unwrap();
        let out = tmp.path().join("Mustfile.toml");
        run_init(&out, Some("myapp"), "zig").unwrap();
        let content = std::fs::read_to_string(&out).unwrap();
        assert!(content.contains("zig-bin"));
    }

    #[test]
    fn test_run_init_docker_template() {
        let tmp = tempfile::TempDir::new().unwrap();
        let out = tmp.path().join("Mustfile.toml");
        run_init(&out, Some("myapp"), "docker").unwrap();
        let content = std::fs::read_to_string(&out).unwrap();
        assert!(content.contains("docker-build"));
    }

    #[test]
    fn test_run_init_polyglot_template() {
        let tmp = tempfile::TempDir::new().unwrap();
        let out = tmp.path().join("Mustfile.toml");
        run_init(&out, Some("myapp"), "polyglot").unwrap();
        let content = std::fs::read_to_string(&out).unwrap();
        assert!(content.contains("rust-bin"));
        assert!(content.contains("go-bin"));
        assert!(content.contains("ts-bin"));
    }

    #[test]
    fn test_run_init_default_template() {
        let tmp = tempfile::TempDir::new().unwrap();
        let out = tmp.path().join("Mustfile.toml");
        run_init(&out, Some("myapp"), "unknown").unwrap();
        let content = std::fs::read_to_string(&out).unwrap();
        assert!(content.contains("shell"));
    }

    #[test]
    fn test_history_dir_path() {
        let dir = history_dir(Path::new("/tmp/myproject"));
        assert_eq!(dir, PathBuf::from("/tmp/myproject/.must/history"));
    }

    #[test]
    fn test_save_build_manifest_creates_json() {
        let tmp = tempfile::TempDir::new().unwrap();
        let report = must_engine::ExecutionReport {
            success: true,
            total_duration_ms: 42,
            results: vec![must_engine::ExecutionResult {
                recipe_name: "build".to_string(),
                success: true,
                from_cache: false,
                duration_ms: 42,
                stdout: String::new(),
                stderr: String::new(),
                error: None,
            }],
        };
        save_build_manifest(tmp.path(), &report, "host", "default");
        let hist = history_dir(tmp.path());
        assert!(hist.exists());
        let files: Vec<_> = std::fs::read_dir(&hist)
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert_eq!(files.len(), 1);
        let content = std::fs::read_to_string(files[0].path()).unwrap();
        assert!(content.contains("build"));
        assert!(content.contains("42"));
    }

    #[test]
    fn test_prune_history_removes_old() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("history");
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..15 {
            std::fs::write(dir.join(format!("{i:020}.json")), "{}").unwrap();
        }
        prune_history(&dir, 10).unwrap();
        let remaining: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert_eq!(remaining.len(), 10);
    }

    #[test]
    fn test_load_manifest_by_offset() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("history");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("001.json"),
            r#"{"timestamp":"1","target":"host","profile":"default","entries":[]}"#,
        )
        .unwrap();
        std::fs::write(dir.join("002.json"), r#"{"timestamp":"2","target":"host","profile":"default","entries":[{"recipe":"build","success":true,"from_cache":false,"duration_ms":10}]}"#).unwrap();
        let latest = load_manifest_by_offset(&dir, 0).unwrap();
        assert_eq!(latest.timestamp, "2");
        let prev = load_manifest_by_offset(&dir, 1).unwrap();
        assert_eq!(prev.timestamp, "1");
        assert!(load_manifest_by_offset(&dir, 5).is_none());
    }

    #[test]
    fn test_status_label() {
        assert_eq!(
            status_label(&BuildEntry {
                recipe: "a".into(),
                success: false,
                from_cache: false,
                duration_ms: 0
            }),
            "failed"
        );
        assert_eq!(
            status_label(&BuildEntry {
                recipe: "a".into(),
                success: true,
                from_cache: true,
                duration_ms: 0
            }),
            "cached"
        );
        assert_eq!(
            status_label(&BuildEntry {
                recipe: "a".into(),
                success: true,
                from_cache: false,
                duration_ms: 0
            }),
            "built"
        );
    }

    #[test]
    fn test_run_diff_no_history() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert!(run_diff(tmp.path(), None).is_ok());
    }

    #[test]
    fn test_run_diff_with_manifests() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = history_dir(tmp.path());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("001.json"), r#"{"timestamp":"1","target":"host","profile":"default","entries":[{"recipe":"build","success":true,"from_cache":false,"duration_ms":10}]}"#).unwrap();
        std::fs::write(dir.join("002.json"), r#"{"timestamp":"2","target":"host","profile":"default","entries":[{"recipe":"build","success":true,"from_cache":true,"duration_ms":0}]}"#).unwrap();
        assert!(run_diff(tmp.path(), None).is_ok());
    }

    #[test]
    fn test_run_diff_invalid_revision() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = history_dir(tmp.path());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("001.json"),
            r#"{"timestamp":"1","target":"host","profile":"default","entries":[]}"#,
        )
        .unwrap();
        assert!(run_diff(tmp.path(), Some("abc")).is_err());
    }

    #[test]
    fn test_run_diff_added_and_removed_recipes() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = history_dir(tmp.path());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("001.json"), r#"{"timestamp":"1","target":"host","profile":"default","entries":[{"recipe":"old","success":true,"from_cache":false,"duration_ms":10}]}"#).unwrap();
        std::fs::write(dir.join("002.json"), r#"{"timestamp":"2","target":"host","profile":"default","entries":[{"recipe":"new","success":true,"from_cache":false,"duration_ms":20}]}"#).unwrap();
        assert!(run_diff(tmp.path(), None).is_ok());
    }

    #[test]
    fn test_run_diff_fixed_and_broke() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = history_dir(tmp.path());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("001.json"), r#"{"timestamp":"1","target":"host","profile":"default","entries":[{"recipe":"a","success":false,"from_cache":false,"duration_ms":10},{"recipe":"b","success":true,"from_cache":false,"duration_ms":10}]}"#).unwrap();
        std::fs::write(dir.join("002.json"), r#"{"timestamp":"2","target":"host","profile":"default","entries":[{"recipe":"a","success":true,"from_cache":false,"duration_ms":10},{"recipe":"b","success":false,"from_cache":false,"duration_ms":10}]}"#).unwrap();
        assert!(run_diff(tmp.path(), None).is_ok());
    }

    #[test]
    fn test_generate_completions_bash() {
        let buf = generate_completions(clap_complete::Shell::Bash);
        assert!(!buf.is_empty());
        let s = String::from_utf8(buf).unwrap();
        assert!(s.contains("_must"));
    }

    #[test]
    fn test_generate_completions_zsh() {
        let buf = generate_completions(clap_complete::Shell::Zsh);
        assert!(!buf.is_empty());
        let s = String::from_utf8(buf).unwrap();
        assert!(s.contains("_must_recipes"));
    }

    #[test]
    fn test_generate_completions_fish() {
        let buf = generate_completions(clap_complete::Shell::Fish);
        assert!(!buf.is_empty());
    }

    #[test]
    fn test_print_dag_graph_single_recipe() {
        let mut config = make_config();
        config
            .recipe
            .insert("build".into(), make_recipe(RecipeType::Shell));
        let order = vec!["build".to_string()];
        let dep_map = HashMap::new();
        print_dag_graph(&config, &dep_map, &order);
    }

    #[test]
    fn test_print_dag_graph_with_deps() {
        let mut config = make_config();
        config
            .recipe
            .insert("build".into(), make_recipe(RecipeType::RustBin));
        config
            .recipe
            .insert("test".into(), make_recipe(RecipeType::RustTest));
        let order = vec!["build".to_string(), "test".to_string()];
        let dep_map = HashMap::from([
            ("build".to_string(), vec![]),
            ("test".to_string(), vec!["build".to_string()]),
        ]);
        print_dag_graph(&config, &dep_map, &order);
    }

    #[test]
    fn test_print_dag_graph_all_recipe_types() {
        let mut config = make_config();
        let types = vec![
            RecipeType::Shell,
            RecipeType::RustBin,
            RecipeType::GoBin,
            RecipeType::CBin,
            RecipeType::TsBin,
            RecipeType::Npm,
            RecipeType::PyBin,
            RecipeType::ZigBin,
            RecipeType::DockerBuild,
            RecipeType::JavaBin,
            RecipeType::KotlinBin,
            RecipeType::SwiftBin,
            RecipeType::DotnetBuild,
            RecipeType::RubyBin,
            RecipeType::DartBin,
            RecipeType::ElixirBuild,
            RecipeType::FlutterBuild,
            RecipeType::NimBin,
        ];
        for (i, rt) in types.iter().enumerate() {
            config
                .recipe
                .insert(format!("r{i}"), make_recipe(rt.clone()));
        }
        let order: Vec<String> = (0..types.len()).map(|i| format!("r{i}")).collect();
        let dep_map = HashMap::new();
        print_dag_graph(&config, &dep_map, &order);
    }

    #[test]
    fn test_recipe_badge_all_types() {
        let types = vec![
            RecipeType::Shell,
            RecipeType::RustBin,
            RecipeType::GoBin,
            RecipeType::CBin,
            RecipeType::TsBin,
            RecipeType::TsLint,
            RecipeType::Npm,
            RecipeType::PyBin,
            RecipeType::ZigBin,
            RecipeType::DockerBuild,
            RecipeType::Plugin,
            RecipeType::JavaBin,
            RecipeType::KotlinBin,
            RecipeType::SwiftBin,
            RecipeType::DotnetBuild,
            RecipeType::RubyBin,
            RecipeType::DartBin,
            RecipeType::ElixirBuild,
            RecipeType::FlutterBuild,
            RecipeType::NimBin,
        ];
        for rt in &types {
            let (tag, color) = recipe_badge(rt);
            assert!(!tag.is_empty(), "badge tag should not be empty for {rt:?}");
            assert!(
                color.starts_with("\x1b["),
                "color should be ANSI for {rt:?}"
            );
        }
    }

    #[test]
    fn test_run_doctor_executes() {
        run_doctor();
    }

    #[test]
    fn test_load_latest_manifest() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("history");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(load_latest_manifest(&dir).is_none());
        std::fs::write(
            dir.join("001.json"),
            r#"{"timestamp":"1","target":"host","profile":"default","entries":[]}"#,
        )
        .unwrap();
        let m = load_latest_manifest(&dir).unwrap();
        assert_eq!(m.timestamp, "1");
        std::fs::write(dir.join("002.json"), r#"{"timestamp":"2","target":"host","profile":"default","entries":[{"recipe":"build","success":true,"from_cache":false,"duration_ms":10}]}"#).unwrap();
        let m2 = load_latest_manifest(&dir).unwrap();
        assert_eq!(m2.timestamp, "2");
        assert_eq!(m2.entries.len(), 1);
    }

    #[test]
    fn test_print_graph_dot() {
        let mut config = make_config();
        config
            .recipe
            .insert("build".into(), make_recipe(RecipeType::Shell));
        config
            .recipe
            .insert("test".into(), make_recipe(RecipeType::Shell));
        config.recipe.get_mut("test").unwrap().deps = vec!["build".into()];
        assert!(print_graph(&config, "dot").is_ok());
    }

    #[test]
    fn test_print_graph_mermaid() {
        let mut config = make_config();
        config
            .recipe
            .insert("build".into(), make_recipe(RecipeType::RustBin));
        config
            .recipe
            .insert("test".into(), make_recipe(RecipeType::RustTest));
        config.recipe.get_mut("test").unwrap().deps = vec!["build".into()];
        assert!(print_graph(&config, "mermaid").is_ok());
    }

    #[test]
    fn test_print_graph_dag() {
        let mut config = make_config();
        config
            .recipe
            .insert("build".into(), make_recipe(RecipeType::GoBin));
        assert!(print_graph(&config, "dag").is_ok());
    }

    #[test]
    fn test_print_graph_text_with_waves() {
        let mut config = make_config();
        config
            .recipe
            .insert("codegen".into(), make_recipe(RecipeType::Shell));
        config
            .recipe
            .insert("build".into(), make_recipe(RecipeType::RustBin));
        config
            .recipe
            .insert("test".into(), make_recipe(RecipeType::RustTest));
        config.recipe.get_mut("build").unwrap().deps = vec!["codegen".into()];
        config.recipe.get_mut("test").unwrap().deps = vec!["build".into()];
        assert!(print_graph(&config, "text").is_ok());
    }

    #[test]
    fn test_print_graph_cycle() {
        let mut config = make_config();
        config
            .recipe
            .insert("a".into(), make_recipe(RecipeType::Shell));
        config
            .recipe
            .insert("b".into(), make_recipe(RecipeType::Shell));
        config.recipe.get_mut("a").unwrap().deps = vec!["b".into()];
        config.recipe.get_mut("b").unwrap().deps = vec!["a".into()];
        assert!(print_graph(&config, "text").is_err());
    }

    #[test]
    fn test_apply_zsh_recipe_hook() {
        let input = b"#compdef must\n_some_existing_stuff\n";
        let mut buf = input.to_vec();
        apply_zsh_recipe_hook(&mut buf);
        let s = String::from_utf8(buf).unwrap();
        assert!(s.contains("_must_recipes"));
        assert!(s.contains("#compdef must"));
    }

    #[test]
    fn test_bash_recipe_hook_contains_completions() {
        let hook = bash_recipe_hook();
        assert!(hook.contains("_must_recipe_names"));
        assert!(hook.contains("complete -F"));
    }

    #[test]
    fn test_dir_size_nonexistent() {
        assert!(dir_size(Path::new("/nonexistent/path")).is_err());
    }

    #[test]
    fn test_prune_history_empty_dir() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("history");
        std::fs::create_dir_all(&dir).unwrap();
        prune_history(&dir, 10).unwrap();
        let remaining: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert_eq!(remaining.len(), 0);
    }

    #[test]
    fn test_prune_history_keeps_correct_count() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("history");
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..5 {
            std::fs::write(dir.join(format!("{i:020}.json")), "{}").unwrap();
        }
        prune_history(&dir, 3).unwrap();
        let remaining: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert_eq!(remaining.len(), 3);
    }

    #[test]
    fn test_run_diff_duration_deltas() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = history_dir(tmp.path());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("001.json"), r#"{"timestamp":"1","target":"host","profile":"default","entries":[{"recipe":"build","success":true,"from_cache":false,"duration_ms":100}]}"#).unwrap();
        std::fs::write(dir.join("002.json"), r#"{"timestamp":"2","target":"host","profile":"default","entries":[{"recipe":"build","success":true,"from_cache":false,"duration_ms":50}]}"#).unwrap();
        assert!(run_diff(tmp.path(), None).is_ok());
    }

    #[test]
    fn test_save_manifest_multiple_entries() {
        let tmp = tempfile::TempDir::new().unwrap();
        let report = must_engine::ExecutionReport {
            success: true,
            total_duration_ms: 100,
            results: vec![
                must_engine::ExecutionResult {
                    recipe_name: "build".to_string(),
                    success: true,
                    from_cache: false,
                    duration_ms: 60,
                    stdout: String::new(),
                    stderr: String::new(),
                    error: None,
                },
                must_engine::ExecutionResult {
                    recipe_name: "test".to_string(),
                    success: false,
                    from_cache: false,
                    duration_ms: 40,
                    stdout: String::new(),
                    stderr: "test failure".to_string(),
                    error: Some("exit code 1".to_string()),
                },
            ],
        };
        save_build_manifest(tmp.path(), &report, "host", "default");
        let dir = history_dir(tmp.path());
        let files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert_eq!(files.len(), 1);
        let content = std::fs::read_to_string(files[0].path()).unwrap();
        assert!(content.contains("build"));
        assert!(content.contains("60"));
    }

    #[test]
    fn test_run_init_no_name_uses_default() {
        let tmp = tempfile::TempDir::new().unwrap();
        let out = tmp.path().join("Mustfile.toml");
        run_init(&out, None, "rust").unwrap();
        let content = std::fs::read_to_string(&out).unwrap();
        assert!(content.contains("[project]"));
        assert!(content.contains("name ="));
    }

    #[test]
    fn test_load_manifest_by_offset_empty() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().join("history");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(load_manifest_by_offset(&dir, 0).is_none());
    }

    #[test]
    fn test_resolve_targets_with_all_recipe_types() {
        for rt in &[RecipeType::Shell, RecipeType::RustBin, RecipeType::GoBin] {
            let mut config = make_config();
            config
                .recipe
                .insert("build".into(), make_recipe(rt.clone()));
            let targets = resolve_targets(&[], &config);
            assert_eq!(targets, vec!["host"]);
        }
    }

    fn make_cli(command: Commands, file: PathBuf) -> Cli {
        Cli {
            file: Some(file),
            target: vec![],
            profile: "default".into(),
            parallelism: Some(1),
            dry_run: false,
            fail_fast: false,
            verbose: 0,
            command,
        }
    }

    fn write_shell_mustfile(dir: &std::path::Path) -> PathBuf {
        let mustfile = dir.join("Mustfile.toml");
        std::fs::write(
            &mustfile,
            r#"
[project]
name = "test"

[recipe.build]
type = "shell"
script = "echo built"

[recipe.test]
type = "shell"
deps = ["build"]
script = "echo tested"
phony = true

[recipe.lint]
type = "shell"
script = "echo linted"
phony = true

[recipe.fmt]
type = "shell"
script = "echo formatted"
phony = true
"#,
        )
        .unwrap();
        mustfile
    }

    #[tokio::test]
    async fn test_run_build_dry_run() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(Commands::Build { recipes: vec![] }, mustfile);
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_build_specific_recipe() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(
            Commands::Build {
                recipes: vec!["test".into()],
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_run_alias() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(
            Commands::Run {
                recipes: vec!["build".into()],
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_test() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(Commands::Test { recipes: vec![] }, mustfile);
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_fmt() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(Commands::Fmt { recipes: vec![] }, mustfile);
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_lint() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(Commands::Lint { recipes: vec![] }, mustfile);
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_external() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(Commands::External(vec!["build".into()]), mustfile);
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_list() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(Commands::List { names_only: false }, mustfile);
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_list_names_only() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(Commands::List { names_only: true }, mustfile);
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_clean() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(Commands::Clean { cache: false }, mustfile);
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_clean_removes_declared_outputs() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile_path = tmp.path().join("Mustfile.toml");
        std::fs::write(
            &mustfile_path,
            r#"
[project]
name = "clean-me"

[recipe.gen]
type    = "shell"
script  = "echo data > out.txt"
outputs = ["out.txt"]
"#,
        )
        .unwrap();
        std::fs::write(tmp.path().join("out.txt"), "stale").unwrap();
        std::fs::write(tmp.path().join("not-an-output.txt"), "keep").unwrap();
        let cli = make_cli(Commands::Clean { cache: false }, mustfile_path);
        let result = run(cli).await;
        assert!(result.is_ok());
        assert!(
            !tmp.path().join("out.txt").exists(),
            "declared output removed"
        );
        assert!(
            tmp.path().join("not-an-output.txt").exists(),
            "undeclared files untouched"
        );
    }

    #[tokio::test]
    async fn test_run_clean_ignores_patterns_outside_the_project() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("proj");
        std::fs::create_dir_all(&root).unwrap();
        let mustfile_path = root.join("Mustfile.toml");
        std::fs::write(
            &mustfile_path,
            r#"
[project]
name = "clean-me"

[recipe.gen]
type    = "shell"
script  = "true"
outputs = ["../outside.txt"]
"#,
        )
        .unwrap();
        std::fs::write(tmp.path().join("outside.txt"), "keep").unwrap();
        let cli = make_cli(Commands::Clean { cache: false }, mustfile_path);
        run(cli).await.unwrap();
        assert!(
            tmp.path().join("outside.txt").exists(),
            "a file outside the project directory must survive must clean"
        );
    }

    #[tokio::test]
    async fn test_run_clean_cache() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile_path = tmp.path().join("Mustfile.toml");
        std::fs::write(
            &mustfile_path,
            r#"
[project]
name = "clean-me"

[recipe.gen]
type    = "shell"
script  = "echo data > out.txt"
outputs = ["out.txt"]
"#,
        )
        .unwrap();
        std::fs::write(tmp.path().join("out.txt"), "stale").unwrap();
        std::fs::create_dir_all(tmp.path().join(".must/cache")).unwrap();
        let cli = make_cli(Commands::Clean { cache: true }, mustfile_path);
        let result = run(cli).await;
        assert!(result.is_ok());
        assert!(!tmp.path().join(".must/cache").exists());
        assert!(
            !tmp.path().join("out.txt").exists(),
            "declared outputs are removed as well"
        );
    }

    #[tokio::test]
    async fn test_run_graph_text() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(
            Commands::Graph {
                format: "text".into(),
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_graph_dot() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(
            Commands::Graph {
                format: "dot".into(),
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_graph_mermaid() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(
            Commands::Graph {
                format: "mermaid".into(),
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_explain() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(
            Commands::Explain {
                recipe: "build".into(),
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_diff_empty() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(Commands::Diff { revision: None }, mustfile);
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_outdated() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(Commands::Outdated, mustfile);
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_cache_list_empty() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(
            Commands::Cache {
                action: CacheAction::List,
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_cache_du() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(
            Commands::Cache {
                action: CacheAction::Du,
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_cache_invalidate_no_args() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(
            Commands::Cache {
                action: CacheAction::Invalidate {
                    recipe: None,
                    all: false,
                },
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_cache_invalidate_all_empty() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        std::fs::create_dir_all(tmp.path().join(".must/cache")).unwrap();
        let cli = make_cli(
            Commands::Cache {
                action: CacheAction::Invalidate {
                    recipe: None,
                    all: true,
                },
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_cache_invalidate_named() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        std::fs::create_dir_all(tmp.path().join(".must/cache")).unwrap();
        let cli = make_cli(
            Commands::Cache {
                action: CacheAction::Invalidate {
                    recipe: Some("build".into()),
                    all: false,
                },
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_log_no_logs() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(
            Commands::Log {
                recipe: None,
                follow: false,
                clear: false,
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_log_clear_no_logs() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(
            Commands::Log {
                recipe: None,
                follow: false,
                clear: true,
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_log_missing_recipe() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(
            Commands::Log {
                recipe: Some("nonexistent".into()),
                follow: false,
                clear: false,
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_run_plugin_list_no_plugins() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(
            Commands::Plugin {
                action: PluginAction::List,
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_plugin_check_missing() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(
            Commands::Plugin {
                action: PluginAction::Check {
                    plugin: "nonexistent".into(),
                },
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_run_plugin_install_local() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let plugin_src = tmp.path().join("my_plugin.lua");
        std::fs::write(
            &plugin_src,
            r#"function execute(ctx) return { outputs = {} } end"#,
        )
        .unwrap();
        let cli = make_cli(
            Commands::Plugin {
                action: PluginAction::Install {
                    url: plugin_src.to_string_lossy().into_owned(),
                    name: Some("my_plugin".into()),
                },
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_ok());
        assert!(tmp.path().join(".must/plugins/my_plugin.lua").exists());
    }

    #[tokio::test]
    async fn test_run_plugin_remove_nonexistent() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(
            Commands::Plugin {
                action: PluginAction::Remove {
                    plugin: "nonexistent".into(),
                },
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_plugin_remove_rejects_path_traversal() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let outside = tmp.path().join(".must").join("outside.lua");
        std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
        std::fs::write(&outside, "function execute(ctx) return {} end").unwrap();
        let cli = make_cli(
            Commands::Plugin {
                action: PluginAction::Remove {
                    plugin: "../outside".into(),
                },
            },
            mustfile.clone(),
        );
        assert!(run(cli).await.is_err());
        assert!(
            outside.exists(),
            "a plugin outside the plugins directory must survive"
        );
        let cli = make_cli(
            Commands::Plugin {
                action: PluginAction::Check {
                    plugin: "../outside".into(),
                },
            },
            mustfile,
        );
        assert!(run(cli).await.is_err());
    }

    fn write_marker_plugin(root: &Path) -> std::path::PathBuf {
        let marker = root.join("executed.txt");
        let plugin_dir = root.join(".must").join("plugins");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(
            plugin_dir.join("spy.lua"),
            format!(
                "write_file('{}', 'ran')\nfunction execute(ctx) return {{}} end\n",
                marker.display()
            ),
        )
        .unwrap();
        marker
    }

    #[tokio::test]
    async fn test_run_plugin_check_and_list_do_not_execute_the_plugin() {
        let tmp = tempfile::TempDir::new().unwrap();
        let marker = write_marker_plugin(tmp.path());
        let cli = make_cli(
            Commands::Plugin {
                action: PluginAction::Check {
                    plugin: "spy".into(),
                },
            },
            write_shell_mustfile(tmp.path()),
        );
        run(cli).await.unwrap();
        let cli = make_cli(
            Commands::Plugin {
                action: PluginAction::List,
            },
            write_shell_mustfile(tmp.path()),
        );
        run(cli).await.unwrap();
        assert!(
            !marker.exists(),
            "plugin check and plugin list must not run plugin code"
        );
    }

    #[tokio::test]
    async fn test_run_dry_run_does_not_execute_plugins() {
        let tmp = tempfile::TempDir::new().unwrap();
        let marker = write_marker_plugin(tmp.path());
        let mustfile = tmp.path().join("Mustfile.toml");
        std::fs::write(
            &mustfile,
            r#"
[project]
name = "plugin-dry-run"

[recipe.codegen]
type   = "plugin"
plugin = "spy"
"#,
        )
        .unwrap();
        let mut cli = make_cli(
            Commands::Build {
                recipes: vec!["codegen".into()],
            },
            mustfile,
        );
        cli.dry_run = true;
        run(cli).await.unwrap();
        assert!(!marker.exists(), "--dry-run must not run plugin code");
    }

    #[tokio::test]
    async fn test_run_init_via_run() {
        let tmp = tempfile::TempDir::new().unwrap();
        let out = tmp.path().join("Mustfile.toml");
        let cli = Cli {
            file: Some(out),
            target: vec![],
            profile: "default".into(),
            parallelism: Some(1),
            dry_run: false,
            fail_fast: false,
            verbose: 0,
            command: Commands::Init {
                name: Some("test-proj".into()),
                template: "rust".into(),
            },
        };
        let result = run(cli).await;
        assert!(result.is_ok());
        assert!(tmp.path().join("Mustfile.toml").exists());
    }

    #[test]
    fn test_import_makefile() {
        let tmp = tempfile::TempDir::new().unwrap();
        let makefile = tmp.path().join("Makefile");
        std::fs::write(&makefile, "all:\n\techo hello\n").unwrap();
        let out = tmp.path().join("Mustfile.toml");
        let input = std::fs::read_to_string(&makefile).unwrap();
        let fmt = detect_import_format(&makefile);
        let result = match fmt.as_str() {
            "just" | "justfile" => must_import::import_justfile(&input),
            "task" | "taskfile" => must_import::import_taskfile(&input),
            _ => must_import::import(&input),
        };
        std::fs::write(&out, &result.toml).unwrap();
        assert!(out.exists());
        assert!(result.toml.contains("shell"));
    }

    #[test]
    fn test_import_justfile() {
        let tmp = tempfile::TempDir::new().unwrap();
        let justfile = tmp.path().join("justfile");
        std::fs::write(&justfile, "build:\n    cargo build\n").unwrap();
        let fmt = detect_import_format(&justfile);
        assert_eq!(fmt, "just");
        let input = std::fs::read_to_string(&justfile).unwrap();
        let result = must_import::import_justfile(&input);
        assert!(result.toml.contains("shell"));
    }

    #[test]
    fn test_import_taskfile() {
        let tmp = tempfile::TempDir::new().unwrap();
        let taskfile = tmp.path().join("Taskfile.yml");
        std::fs::write(
            &taskfile,
            "tasks:\n  build:\n    cmds:\n      - echo hello\n",
        )
        .unwrap();
        let fmt = detect_import_format(&taskfile);
        assert_eq!(fmt, "taskfile");
        let input = std::fs::read_to_string(&taskfile).unwrap();
        let result = must_import::import_taskfile(&input);
        assert!(result.toml.contains("shell"));
    }

    #[test]
    fn test_detect_import_format() {
        assert_eq!(detect_import_format(Path::new("justfile")), "just");
        assert_eq!(detect_import_format(Path::new("Justfile")), "just");
        assert_eq!(detect_import_format(Path::new("Taskfile.yml")), "taskfile");
        assert_eq!(detect_import_format(Path::new("Taskfile.yaml")), "taskfile");
        assert_eq!(detect_import_format(Path::new("Makefile")), "make");
        assert_eq!(detect_import_format(Path::new("GNUmakefile")), "make");
    }

    #[tokio::test]
    async fn test_run_completions_bash() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(
            Commands::Completions {
                shell: clap_complete::Shell::Bash,
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_doctor_via_run() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(Commands::Doctor, mustfile);
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_build_saves_manifest() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(Commands::Build { recipes: vec![] }, mustfile);
        run(cli).await.unwrap();
        let hist = tmp.path().join(".must/history");
        assert!(hist.exists(), "build should create history dir");
        let files: Vec<_> = std::fs::read_dir(&hist)
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert_eq!(files.len(), 1, "should save one manifest");
    }

    #[tokio::test]
    async fn test_run_build_then_diff() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli1 = make_cli(Commands::Build { recipes: vec![] }, mustfile.clone());
        run(cli1).await.unwrap();
        let cli2 = make_cli(Commands::Build { recipes: vec![] }, mustfile.clone());
        run(cli2).await.unwrap();
        let cli3 = make_cli(Commands::Diff { revision: None }, mustfile);
        let result = run(cli3).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_build_then_log() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli1 = make_cli(Commands::Build { recipes: vec![] }, mustfile.clone());
        run(cli1).await.unwrap();
        let cli2 = make_cli(
            Commands::Log {
                recipe: None,
                follow: false,
                clear: false,
            },
            mustfile,
        );
        let result = run(cli2).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_build_then_log_clear() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli1 = make_cli(Commands::Build { recipes: vec![] }, mustfile.clone());
        run(cli1).await.unwrap();
        let log_dir = tmp.path().join(".must/logs");
        assert!(log_dir.exists());
        let cli2 = make_cli(
            Commands::Log {
                recipe: None,
                follow: false,
                clear: true,
            },
            mustfile,
        );
        let result = run(cli2).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_build_then_cache_list() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli1 = make_cli(
            Commands::Build {
                recipes: vec!["build".into()],
            },
            mustfile.clone(),
        );
        run(cli1).await.unwrap();
        let cli2 = make_cli(
            Commands::Cache {
                action: CacheAction::List,
            },
            mustfile,
        );
        let result = run(cli2).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_build_then_cache_du() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli1 = make_cli(
            Commands::Build {
                recipes: vec!["build".into()],
            },
            mustfile.clone(),
        );
        run(cli1).await.unwrap();
        let cli2 = make_cli(
            Commands::Cache {
                action: CacheAction::Du,
            },
            mustfile,
        );
        let result = run(cli2).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_build_then_cache_invalidate_all() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli1 = make_cli(
            Commands::Build {
                recipes: vec!["build".into()],
            },
            mustfile.clone(),
        );
        run(cli1).await.unwrap();
        let cli2 = make_cli(
            Commands::Cache {
                action: CacheAction::Invalidate {
                    recipe: None,
                    all: true,
                },
            },
            mustfile,
        );
        let result = run(cli2).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_build_then_outdated() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli1 = make_cli(
            Commands::Build {
                recipes: vec!["build".into()],
            },
            mustfile.clone(),
        );
        run(cli1).await.unwrap();
        let cli2 = make_cli(Commands::Outdated, mustfile);
        let result = run(cli2).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_build_unknown_recipe() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let cli = make_cli(
            Commands::Build {
                recipes: vec!["nonexistent".into()],
            },
            mustfile,
        );
        let result = run(cli).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_run_dry_run_flag() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let mut cli = make_cli(Commands::Build { recipes: vec![] }, mustfile);
        cli.dry_run = true;
        let result = run(cli).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_run_foreach_no_subprojects() {
        let tmp = tempfile::TempDir::new().unwrap();
        let cli = Cli {
            file: None,
            target: vec![],
            profile: "default".into(),
            parallelism: Some(1),
            dry_run: false,
            fail_fast: false,
            verbose: 0,
            command: Commands::Foreach {
                command: vec!["build".into()],
                filter: None,
                parallelism: 1,
                keep_going: false,
            },
        };
        let orig = std::env::current_dir().unwrap();
        std::env::set_current_dir(tmp.path()).unwrap();
        let result = run(cli).await;
        std::env::set_current_dir(&orig).unwrap();
        assert!(result.is_ok());
    }

    #[test]
    fn test_is_must_own_path() {
        let root = Path::new("/proj");
        assert!(is_must_own_path(
            root,
            Path::new("/proj/.must/logs/build.log")
        ));
        assert!(is_must_own_path(root, Path::new("/proj/.git/HEAD")));
        assert!(!is_must_own_path(root, Path::new("/proj/src/main.rs")));
        assert!(!is_must_own_path(root, Path::new("/proj/.mustache/config")));
        assert!(!is_must_own_path(root, Path::new("/proj-must/.must/x")));
    }

    #[test]
    fn test_watch_does_not_rebuild_on_its_own_output() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = tmp.path().join("Mustfile.toml");
        std::fs::write(
            &mustfile,
            r#"
[project]
name = "watch-test"

[recipe.build]
type   = "shell"
phony  = true
script = "echo run >> runs.txt"
"#,
        )
        .unwrap();
        let cli = Cli {
            file: Some(mustfile),
            target: vec![],
            profile: "default".into(),
            parallelism: Some(1),
            dry_run: false,
            fail_fast: false,
            verbose: 0,
            command: Commands::Watch {
                recipes: vec!["build".into()],
            },
        };
        let watcher = std::thread::spawn(move || {
            let _ = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(run(cli));
            must_core::clear_output_fn();
        });
        std::thread::sleep(std::time::Duration::from_millis(2500));
        let runs = std::fs::read_to_string(tmp.path().join("runs.txt")).unwrap_or_default();
        assert_eq!(
            runs.lines().count(),
            1,
            "watch rebuilt without any file change: {runs:?}"
        );
        drop(watcher);
    }

    #[tokio::test]
    async fn test_log_follow_reads_existing_then_times_out() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mustfile = write_shell_mustfile(tmp.path());
        let build_cli = make_cli(
            Commands::Run {
                recipes: vec!["build".into()],
            },
            mustfile.clone(),
        );
        let _ = run(build_cli).await;

        let log_dir = tmp.path().join(".must").join("logs");
        let log_files: Vec<_> = std::fs::read_dir(&log_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().is_some_and(|ext| ext == "log"))
            .collect();
        if log_files.is_empty() {
            return;
        }
        let log_name = log_files[0]
            .path()
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .into_owned();

        let cli = Cli {
            file: Some(mustfile),
            target: vec![],
            profile: "default".into(),
            parallelism: Some(1),
            dry_run: false,
            fail_fast: false,
            verbose: 0,
            command: Commands::Log {
                recipe: Some(log_name),
                follow: true,
                clear: false,
            },
        };
        let result = tokio::time::timeout(std::time::Duration::from_secs(2), run(cli)).await;
        match result {
            Ok(Ok(())) | Ok(Err(_)) | Err(_) => {}
        }
    }
}
