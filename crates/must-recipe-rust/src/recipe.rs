use crate::toolchain::rustc_version;
use must_cache::hash::compute_hash;
use must_config::schema::{CrossBackend, CrossConfig};
use must_core::{
    BuildContext, CacheKey, CacheStrategy, Error, Recipe, RecipeOutput, Result, display_args,
    run_command,
};
use must_toolchain::{
    discover_cross_compiler, rust_cross_env, rust_install_hint, rust_target_installed,
};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

// ── Shared helpers ─────────────────────────────────────────────────────────────

fn cargo_dir(workdir: Option<&str>, ctx: &BuildContext) -> PathBuf {
    match workdir {
        Some(dir) => ctx.project_root.join(dir),
        None => ctx.project_root.clone(),
    }
}

fn workdir_suffix(workdir: Option<&str>) -> String {
    workdir
        .map(|dir| format!(" (in {dir})"))
        .unwrap_or_default()
}

fn binary_name(package: &str, ctx: &BuildContext) -> String {
    let windows = if ctx.target == "host" {
        cfg!(windows)
    } else {
        ctx.target.split('-').nth(2) == Some("windows")
    };
    if windows {
        format!("{package}.exe")
    } else {
        package.to_string()
    }
}

fn target_args(ctx: &BuildContext) -> Vec<String> {
    if ctx.target == "host" {
        Vec::new()
    } else {
        vec!["--target".to_string(), ctx.target.clone()]
    }
}

fn cross_config<'a>(
    cross: &'a HashMap<String, CrossConfig>,
    ctx: &BuildContext,
) -> Option<&'a CrossConfig> {
    if ctx.target == "host" {
        None
    } else {
        cross.get(&ctx.target)
    }
}

fn cross_program(cross: &HashMap<String, CrossConfig>, ctx: &BuildContext) -> &'static str {
    match cross_config(cross, ctx).and_then(|c| c.cross.as_ref()) {
        Some(CrossBackend::Container) => "cross",
        _ => "cargo",
    }
}

fn discovered_linker(ctx: &BuildContext) -> Option<String> {
    discover_cross_compiler(&ctx.target).map(|path| path.display().to_string())
}

fn add_linker_env(
    cross: &HashMap<String, CrossConfig>,
    ctx: &BuildContext,
    discovered: impl FnOnce() -> Option<String>,
    env: &mut HashMap<String, String>,
) {
    if ctx.target == "host" {
        return;
    }
    let config = cross_config(cross, ctx);
    if config.is_some_and(|c| c.cross == Some(CrossBackend::Container)) {
        return;
    }
    match config.and_then(|c| c.linker.as_deref()) {
        Some(configured) => {
            env.extend(rust_cross_env(&ctx.target, Some(configured)));
        }
        None => {
            for (key, value) in rust_cross_env(&ctx.target, discovered().as_deref()) {
                env.entry(key).or_insert(value);
            }
        }
    }
}

fn append_hint(stderr: &mut String, hint: &str) {
    if !stderr.is_empty() && !stderr.ends_with('\n') {
        stderr.push('\n');
    }
    stderr.push_str(hint);
}

fn cross_test_runner_hint(
    stdout: &str,
    stderr: &str,
    cross: &HashMap<String, CrossConfig>,
    ctx: &BuildContext,
) -> Option<String> {
    if ctx.target == "host" || cross_program(cross, ctx) != "cargo" {
        return None;
    }
    let results_were_printed = stdout.contains("test result:");
    let binary_did_not_start = stderr.contains("process didn't exit successfully")
        || stderr.contains("could not execute process");
    (binary_did_not_start && !results_were_printed).then(|| {
        format!(
            "hint: tests built for '{}' cannot usually run on this host; configure a runner for the target in .cargo/config.toml, or set cross = \"container\"",
            ctx.target
        )
    })
}

fn check_rust_target(ctx: &BuildContext, program: &str) -> Result<()> {
    if program != "cross" && rust_target_installed(&ctx.target) == Some(false) {
        return Err(Error::ToolchainNotFound {
            target: ctx.target.clone(),
            hint: rust_install_hint(&ctx.target),
        });
    }
    Ok(())
}

fn cross_flags(
    flags: &mut BTreeMap<String, String>,
    cross: &HashMap<String, CrossConfig>,
    ctx: &BuildContext,
) {
    if let Some(cfg) = cross_config(cross, ctx) {
        if let Some(linker) = &cfg.linker {
            flags.insert("linker".to_string(), linker.clone());
        }
        flags.insert(
            "container".to_string(),
            matches!(cfg.cross, Some(CrossBackend::Container)).to_string(),
        );
    }
}

fn run_cargo_step(
    ctx: &BuildContext,
    cross: &HashMap<String, CrossConfig>,
    workdir: Option<&str>,
    args: Vec<String>,
    env: &HashMap<String, String>,
    failure_hint: impl Fn(&str, &str) -> Option<String>,
) -> Result<RecipeOutput> {
    let program = cross_program(cross, ctx);
    if ctx.dry_run {
        return Ok(RecipeOutput {
            recipe_name: String::new(),
            from_cache: false,
            outputs: Vec::new(),
            stdout: format!(
                "[dry-run] {program} {}{}",
                display_args(&args),
                workdir_suffix(workdir)
            ),
            stderr: String::new(),
            duration_ms: 0,
        });
    }
    check_rust_target(ctx, program)?;
    let mut extra_env = env.clone();
    add_linker_env(cross, ctx, || discovered_linker(ctx), &mut extra_env);
    let dir = cargo_dir(workdir, ctx);
    run_cargo(program, &args, &dir, ctx, &extra_env, failure_hint)
}

fn run_cargo(
    program: &str,
    args: &[String],
    dir: &Path,
    ctx: &BuildContext,
    extra_env: &HashMap<String, String>,
    failure_hint: impl Fn(&str, &str) -> Option<String>,
) -> Result<RecipeOutput> {
    let hint = if program == "cross" {
        "Install cross: https://cross.rs/"
    } else {
        "Install Rust: https://rustup.rs"
    };
    let start = Instant::now();
    let mut cmd = Command::new(program);
    cmd.args(args);
    cmd.current_dir(dir);
    cmd.env_clear();
    for (k, v) in &ctx.env {
        cmd.env(k, v);
    }
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let out = run_command(&mut cmd, program, hint)?;
    let duration_ms = start.elapsed().as_millis() as u64;
    if out.status.success() {
        return Ok(RecipeOutput {
            recipe_name: program.to_string(),
            from_cache: false,
            outputs: Vec::new(),
            stdout: out.stdout,
            stderr: out.stderr,
            duration_ms,
        });
    }
    let mut stderr = out.stderr;
    if let Some(line) = failure_hint(&out.stdout, &stderr) {
        append_hint(&mut stderr, &line);
    }
    Err(Error::RecipeFailed {
        name: program.to_string(),
        code: out.status.code().unwrap_or(-1),
        stderr,
    })
}

fn make_cache_key(
    recipe_name: &str,
    recipe_type: &str,
    ctx: &BuildContext,
    extra_env: &HashMap<String, String>,
    extra_flags: &BTreeMap<String, String>,
) -> CacheKey {
    let env_btree: BTreeMap<String, String> = ctx
        .env
        .iter()
        .chain(extra_env.iter())
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let hash = compute_hash(
        recipe_name,
        recipe_type,
        &[], // no explicit input files — cargo tracks its own deps
        &env_btree,
        &rustc_version(),
        extra_flags,
    );
    CacheKey {
        recipe: recipe_name.to_string(),
        target: ctx.target.clone(),
        profile: ctx.profile.clone(),
        hash,
    }
}

// ── RustBinRecipe ─────────────────────────────────────────────────────────────

pub struct RustBinRecipe {
    pub name: String,
    pub deps: Vec<String>,
    pub package: String,
    pub features: Vec<String>,
    pub release: bool,
    pub env: HashMap<String, String>,
    pub workdir: Option<String>,
    pub cross: HashMap<String, CrossConfig>,
}

impl RustBinRecipe {
    pub fn new(name: impl Into<String>, package: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            deps: Vec::new(),
            package: package.into(),
            features: Vec::new(),
            release: false,
            env: HashMap::new(),
            workdir: None,
            cross: HashMap::new(),
        }
    }

    fn extra_flags(&self) -> BTreeMap<String, String> {
        let mut m = BTreeMap::new();
        m.insert("package".to_string(), self.package.clone());
        m.insert("features".to_string(), self.features.join(","));
        m.insert("release".to_string(), self.release.to_string());
        m.insert(
            "workdir".to_string(),
            self.workdir.clone().unwrap_or_default(),
        );
        m
    }
}

impl Recipe for RustBinRecipe {
    fn name(&self) -> &str {
        &self.name
    }
    fn deps(&self) -> &[String] {
        &self.deps
    }
    fn inputs(&self, _ctx: &BuildContext) -> Result<Vec<PathBuf>> {
        Ok(vec![])
    }
    fn outputs(&self, ctx: &BuildContext) -> Result<Vec<PathBuf>> {
        let profile = if self.release { "release" } else { "debug" };
        let mut output = cargo_dir(self.workdir.as_deref(), ctx).join("target");
        if ctx.target != "host" {
            output.push(&ctx.target);
        }
        Ok(vec![
            output.join(profile).join(binary_name(&self.package, ctx)),
        ])
    }
    fn cache_strategy(&self) -> CacheStrategy {
        CacheStrategy::Never
    }

    fn cache_key(&self, ctx: &BuildContext) -> Result<CacheKey> {
        let mut flags = self.extra_flags();
        cross_flags(&mut flags, &self.cross, ctx);
        Ok(make_cache_key(
            &self.name, "rust-bin", ctx, &self.env, &flags,
        ))
    }

    fn execute(&self, ctx: &BuildContext) -> Result<RecipeOutput> {
        let mut args = vec!["build".to_string(), "-p".to_string(), self.package.clone()];
        if !self.features.is_empty() {
            args.push("--features".to_string());
            args.push(self.features.join(","));
        }
        if self.release {
            args.push("--release".to_string());
        }
        args.extend(target_args(ctx));

        let mut result = run_cargo_step(
            ctx,
            &self.cross,
            self.workdir.as_deref(),
            args,
            &self.env,
            |_, _| None,
        )?;
        result.recipe_name = self.name.clone();
        result.outputs = self.outputs(ctx)?;
        Ok(result)
    }
}

// ── RustLibRecipe ─────────────────────────────────────────────────────────────

pub struct RustLibRecipe {
    pub name: String,
    pub deps: Vec<String>,
    pub package: String,
    pub features: Vec<String>,
    pub release: bool,
    pub env: HashMap<String, String>,
    pub workdir: Option<String>,
    pub cross: HashMap<String, CrossConfig>,
}

impl RustLibRecipe {
    pub fn new(name: impl Into<String>, package: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            deps: Vec::new(),
            package: package.into(),
            features: Vec::new(),
            release: false,
            env: HashMap::new(),
            workdir: None,
            cross: HashMap::new(),
        }
    }
}

impl Recipe for RustLibRecipe {
    fn name(&self) -> &str {
        &self.name
    }
    fn deps(&self) -> &[String] {
        &self.deps
    }
    fn inputs(&self, _ctx: &BuildContext) -> Result<Vec<PathBuf>> {
        Ok(vec![])
    }
    fn outputs(&self, _ctx: &BuildContext) -> Result<Vec<PathBuf>> {
        Ok(vec![])
    }
    fn cache_strategy(&self) -> CacheStrategy {
        CacheStrategy::Never
    }

    fn cache_key(&self, ctx: &BuildContext) -> Result<CacheKey> {
        let mut flags = BTreeMap::new();
        flags.insert("package".to_string(), self.package.clone());
        flags.insert("features".to_string(), self.features.join(","));
        flags.insert(
            "workdir".to_string(),
            self.workdir.clone().unwrap_or_default(),
        );
        cross_flags(&mut flags, &self.cross, ctx);
        Ok(make_cache_key(
            &self.name, "rust-lib", ctx, &self.env, &flags,
        ))
    }

    fn execute(&self, ctx: &BuildContext) -> Result<RecipeOutput> {
        let mut args = vec![
            "build".to_string(),
            "--lib".to_string(),
            "--package".to_string(),
            self.package.clone(),
        ];
        if !self.features.is_empty() {
            args.push("--features".to_string());
            args.push(self.features.join(","));
        }
        if self.release {
            args.push("--release".to_string());
        }
        args.extend(target_args(ctx));
        let mut result = run_cargo_step(
            ctx,
            &self.cross,
            self.workdir.as_deref(),
            args,
            &self.env,
            |_, _| None,
        )?;
        result.recipe_name = self.name.clone();
        Ok(result)
    }
}

// ── RustTestRecipe ────────────────────────────────────────────────────────────

pub struct RustTestRecipe {
    pub name: String,
    pub deps: Vec<String>,
    pub package: String,
    pub test_filter: Option<String>,
    pub env: HashMap<String, String>,
    pub workdir: Option<String>,
    pub cross: HashMap<String, CrossConfig>,
}

impl RustTestRecipe {
    pub fn new(name: impl Into<String>, package: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            deps: Vec::new(),
            package: package.into(),
            test_filter: None,
            env: HashMap::new(),
            workdir: None,
            cross: HashMap::new(),
        }
    }
}

impl Recipe for RustTestRecipe {
    fn name(&self) -> &str {
        &self.name
    }
    fn deps(&self) -> &[String] {
        &self.deps
    }
    fn inputs(&self, _ctx: &BuildContext) -> Result<Vec<PathBuf>> {
        Ok(vec![])
    }
    fn outputs(&self, _ctx: &BuildContext) -> Result<Vec<PathBuf>> {
        Ok(vec![])
    }
    fn cache_strategy(&self) -> CacheStrategy {
        CacheStrategy::Never
    }

    fn cache_key(&self, ctx: &BuildContext) -> Result<CacheKey> {
        let mut flags = BTreeMap::new();
        flags.insert("package".to_string(), self.package.clone());
        if let Some(f) = &self.test_filter {
            flags.insert("filter".to_string(), f.clone());
        }
        flags.insert(
            "workdir".to_string(),
            self.workdir.clone().unwrap_or_default(),
        );
        cross_flags(&mut flags, &self.cross, ctx);
        Ok(make_cache_key(
            &self.name,
            "rust-test",
            ctx,
            &self.env,
            &flags,
        ))
    }

    fn execute(&self, ctx: &BuildContext) -> Result<RecipeOutput> {
        // Tests are always re-run (no cache for test results — results can change with env)
        let mut args = vec![
            "test".to_string(),
            "--package".to_string(),
            self.package.clone(),
        ];
        if let Some(filter) = &self.test_filter {
            args.push(filter.clone());
        }
        args.extend(target_args(ctx));
        let result = run_cargo_step(
            ctx,
            &self.cross,
            self.workdir.as_deref(),
            args,
            &self.env,
            |stdout, stderr| cross_test_runner_hint(stdout, stderr, &self.cross, ctx),
        );
        let mut result = result?;
        result.recipe_name = self.name.clone();
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use must_core::Cache;
    use must_core::Recipe;
    use std::cell::Cell;
    use std::path::PathBuf;

    fn ctx() -> BuildContext {
        BuildContext {
            project_root: PathBuf::from("/tmp"),
            cache_dir: PathBuf::from("/tmp/.must/cache"),
            log_dir: PathBuf::from("/tmp/mustfile-test/logs"),
            target: "host".to_string(),
            profile: "default".to_string(),
            env: HashMap::new(),
            dry_run: false,
            parallelism: 1,
            cache: None,
        }
    }

    // ── RustBinRecipe ─────────────────────────────────────────────────────────

    #[test]
    fn rust_bin_cache_strategy_is_never() {
        let r = RustBinRecipe::new("build", "myapp");
        assert_eq!(r.cache_strategy(), CacheStrategy::Never);
    }

    #[test]
    fn rust_bin_cache_key_reacts_to_recipe_env() {
        let mut r1 = RustBinRecipe::new("build", "myapp");
        r1.env.insert("GOFLAGS".to_string(), "a".to_string());
        let mut r2 = RustBinRecipe::new("build", "myapp");
        r2.env.insert("GOFLAGS".to_string(), "b".to_string());
        let c = ctx();
        assert_ne!(
            r1.cache_key(&c).unwrap().hash,
            r2.cache_key(&c).unwrap().hash,
            "recipe-scoped env must be part of the cache key"
        );
    }

    #[test]
    fn workdir_shows_in_the_dry_run_and_changes_the_cache_key() {
        let mut recipe = RustBinRecipe::new("bin", "app");
        let without = recipe.cache_key(&ctx()).unwrap();
        recipe.workdir = Some("crates/app".to_string());
        let with = recipe.cache_key(&ctx()).unwrap();
        assert_ne!(without.hash, with.hash);

        let mut c = ctx();
        c.dry_run = true;
        let out = recipe.execute(&c).unwrap();
        assert_eq!(out.stdout, "[dry-run] cargo build -p app (in crates/app)");
    }

    fn cross_target_context(target: &str) -> BuildContext {
        let mut c = ctx();
        c.target = target.to_string();
        c
    }

    fn cross(target: &str, linker: Option<&str>, container: bool) -> HashMap<String, CrossConfig> {
        HashMap::from([(
            target.to_string(),
            CrossConfig {
                linker: linker.map(str::to_string),
                cross: container.then_some(CrossBackend::Container),
                ar: None,
                sysroot: None,
            },
        )])
    }

    #[test]
    fn target_is_passed_to_cargo() {
        let mut recipe = RustBinRecipe::new("bin", "app");
        recipe.release = true;
        let mut c = cross_target_context("aarch64-unknown-linux-gnu");
        c.dry_run = true;
        let out = recipe.execute(&c).unwrap();
        assert_eq!(
            out.stdout,
            "[dry-run] cargo build -p app --release --target aarch64-unknown-linux-gnu"
        );
    }

    #[test]
    fn host_target_keeps_the_command_unchanged() {
        let mut c = ctx();
        c.dry_run = true;
        let out = RustBinRecipe::new("bin", "app").execute(&c).unwrap();
        assert_eq!(out.stdout, "[dry-run] cargo build -p app");
    }

    #[test]
    fn container_cross_config_runs_cross() {
        let mut recipe = RustBinRecipe::new("bin", "app");
        recipe.cross = cross("aarch64-unknown-linux-gnu", None, true);
        let mut c = cross_target_context("aarch64-unknown-linux-gnu");
        c.dry_run = true;
        let out = recipe.execute(&c).unwrap();
        assert_eq!(
            out.stdout,
            "[dry-run] cross build -p app --target aarch64-unknown-linux-gnu"
        );
    }

    #[test]
    fn cross_settings_only_apply_to_their_target() {
        let mut recipe = RustBinRecipe::new("bin", "app");
        recipe.cross = cross("aarch64-unknown-linux-gnu", Some("my-gcc"), true);
        let mut host = ctx();
        host.dry_run = true;
        assert_eq!(
            recipe.execute(&host).unwrap().stdout,
            "[dry-run] cargo build -p app"
        );

        let other = cross_target_context("x86_64-unknown-linux-gnu");
        let mut env = HashMap::new();
        add_linker_env(&recipe.cross, &other, || None, &mut env);
        assert!(env.is_empty(), "{env:?}");
    }

    #[test]
    fn table_linker_wins_over_the_recipe_env() {
        let table = cross("wasm32-unknown-unknown", Some("wasm-ld"), false);
        let c = cross_target_context("wasm32-unknown-unknown");
        let mut env = HashMap::from([(
            "CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER".to_string(),
            "from-the-recipe-env".to_string(),
        )]);
        add_linker_env(&table, &c, || Some("discovered".to_string()), &mut env);
        assert_eq!(env["CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER"], "wasm-ld");
    }

    #[test]
    fn discovery_does_not_clobber_the_recipe_env() {
        let c = cross_target_context("wasm32-unknown-unknown");
        let key = "CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER";
        let mut env = HashMap::from([(key.to_string(), "from-the-recipe-env".to_string())]);
        add_linker_env(
            &HashMap::new(),
            &c,
            || Some("discovered".to_string()),
            &mut env,
        );
        assert_eq!(env[key], "from-the-recipe-env");

        let mut empty = HashMap::new();
        add_linker_env(
            &HashMap::new(),
            &c,
            || Some("discovered".to_string()),
            &mut empty,
        );
        assert_eq!(empty[key], "discovered");
    }

    #[test]
    fn linker_environment_is_left_to_cross_in_a_container_build() {
        let table = cross("wasm32-unknown-unknown", Some("wasm-ld"), true);
        let c = cross_target_context("wasm32-unknown-unknown");
        let mut env = HashMap::new();
        add_linker_env(&table, &c, || Some("discovered".to_string()), &mut env);
        assert!(env.is_empty(), "{env:?}");

        let mut host = HashMap::new();
        add_linker_env(&table, &ctx(), || Some("discovered".to_string()), &mut host);
        assert!(host.is_empty(), "{host:?}");
    }

    #[test]
    fn the_linker_is_only_looked_up_when_it_is_used() {
        let c = cross_target_context("wasm32-unknown-unknown");
        let key = "CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER";
        let lookups = Cell::new(0);
        let discover = || {
            lookups.set(lookups.get() + 1);
            Some("discovered".to_string())
        };

        let mut container = HashMap::new();
        add_linker_env(
            &cross("wasm32-unknown-unknown", None, true),
            &c,
            discover,
            &mut container,
        );
        assert_eq!(
            (lookups.get(), container.is_empty()),
            (0, true),
            "container build"
        );

        let mut configured = HashMap::new();
        add_linker_env(
            &cross("wasm32-unknown-unknown", Some("wasm-ld"), false),
            &c,
            discover,
            &mut configured,
        );
        assert_eq!(
            (lookups.get(), configured.get(key).map(String::as_str)),
            (0, Some("wasm-ld")),
            "the cross table names the linker"
        );

        let mut host = HashMap::new();
        add_linker_env(&HashMap::new(), &ctx(), discover, &mut host);
        assert_eq!((lookups.get(), host.is_empty()), (0, true), "host build");

        let mut discovered = HashMap::new();
        add_linker_env(&HashMap::new(), &c, discover, &mut discovered);
        assert_eq!(
            (lookups.get(), discovered.get(key).map(String::as_str)),
            (1, Some("discovered")),
            "nothing else names the linker"
        );
    }

    #[test]
    fn runner_hint_only_follows_a_test_binary_that_did_not_start() {
        let c = cross_target_context("x86_64-unknown-linux-gnu");
        let hint = |stdout: &str, stderr: &str| {
            cross_test_runner_hint(stdout, stderr, &HashMap::new(), &c)
        };
        let binary = "/p/target/x86_64-unknown-linux-gnu/debug/deps/app-1a2b";
        let not_executable = format!(
            "error: test failed, to rerun pass `--lib`\n\nCaused by:\n  process didn't exit successfully: `{binary}` (exit status: 126)"
        );
        let runner_missing = "error: test failed, to rerun pass `--lib`\n\nCaused by:\n  could not execute process `qemu-x86_64 /p/app-1a2b` (never executed)\n\nCaused by:\n  No such file or directory (os error 2)";
        let tests_ran = "running 1 test\ntest x ... FAILED\n\nfailures:\n    test x\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s";
        let did_not_compile = "error[E0425]: cannot find function\nerror: could not compile `app` (lib test) due to 1 previous error";
        let only_the_error_line = "error: test failed, to rerun pass `--lib`";

        for stderr in [&not_executable, runner_missing] {
            let hint = hint("", stderr).unwrap_or_else(|| panic!("no hint for\n{stderr}"));
            assert!(
                hint.contains("built for 'x86_64-unknown-linux-gnu'"),
                "{hint}"
            );
            assert!(hint.contains(".cargo/config.toml"), "{hint}");
            assert!(hint.contains("cross = \"container\""), "{hint}");
        }
        assert_eq!(hint(tests_ran, only_the_error_line), None, "a test failed");
        assert_eq!(hint("", did_not_compile), None, "the tests did not compile");
        assert_eq!(
            hint("test result: ok.", &not_executable),
            None,
            "results were printed"
        );
        assert_eq!(
            cross_test_runner_hint("", &not_executable, &HashMap::new(), &ctx()),
            None,
            "the host can run its own tests"
        );
        assert_eq!(
            cross_test_runner_hint(
                "",
                &not_executable,
                &cross("x86_64-unknown-linux-gnu", None, true),
                &c
            ),
            None,
            "cross runs the tests in a container"
        );
    }

    #[cfg(unix)]
    fn failed_step_stderr(
        ctx: &BuildContext,
        script: &str,
        failure_hint: impl Fn(&str, &str) -> Option<String>,
    ) -> String {
        let args = ["-c".to_string(), script.to_string()];
        let err = run_cargo(
            "/bin/sh",
            &args,
            Path::new("/tmp"),
            ctx,
            &HashMap::new(),
            failure_hint,
        )
        .expect_err("the step should fail");
        let Error::RecipeFailed { name, stderr, .. } = err else {
            panic!("expected the failed step to be reported, got {err:?}");
        };
        assert_eq!(name, "/bin/sh");
        stderr
    }

    #[test]
    #[cfg(unix)]
    fn a_failed_step_ends_with_the_hint_its_failure_asked_for() {
        let without_hint = failed_step_stderr(&ctx(), "echo trouble >&2; exit 1", |_, _| None);
        assert_eq!(without_hint, "trouble\n");
        let with_hint = failed_step_stderr(&ctx(), "printf trouble >&2; exit 1", |_, _| {
            Some("hint: do this".to_string())
        });
        assert_eq!(with_hint, "trouble\nhint: do this");
        let c = cross_target_context("x86_64-unknown-linux-gnu");
        let script = "echo 'process didn'\\''t exit successfully' >&2; exit 101";
        let stderr = failed_step_stderr(&c, script, |out, err| {
            cross_test_runner_hint(out, err, &HashMap::new(), &c)
        });
        assert_eq!(
            stderr,
            "process didn't exit successfully\nhint: tests built for 'x86_64-unknown-linux-gnu' cannot usually run on this host; configure a runner for the target in .cargo/config.toml, or set cross = \"container\""
        );
    }

    #[test]
    fn missing_rust_target_is_reported_before_cargo_runs() {
        let c = cross_target_context("nope-unknown-linux-gnu");
        match RustBinRecipe::new("bin", "app").execute(&c) {
            Err(Error::ToolchainNotFound { target, hint }) => {
                assert_eq!(target, "nope-unknown-linux-gnu");
                assert!(
                    hint.contains("rustup target add nope-unknown-linux-gnu"),
                    "{hint}"
                );
            }
            Err(Error::RecipeFailed { .. }) | Err(Error::ToolNotFound { .. }) => {}
            other => panic!("expected a toolchain or cargo error, got {other:?}"),
        }
    }

    #[test]
    fn outputs_sit_under_the_target_directory() {
        let recipe = RustBinRecipe::new("bin", "app");
        let host = recipe.outputs(&ctx()).unwrap();
        assert_eq!(host, vec![PathBuf::from("/tmp/target/debug/app")]);
        let cross = recipe
            .outputs(&cross_target_context("aarch64-unknown-linux-gnu"))
            .unwrap();
        assert_eq!(
            cross,
            vec![PathBuf::from(
                "/tmp/target/aarch64-unknown-linux-gnu/debug/app"
            )]
        );
    }

    #[test]
    fn windows_binaries_are_reported_with_their_suffix() {
        let recipe = RustBinRecipe::new("bin", "app");
        for target in ["x86_64-pc-windows-msvc", "i686-pc-windows-gnu"] {
            assert_eq!(
                recipe.outputs(&cross_target_context(target)).unwrap(),
                vec![PathBuf::from(format!("/tmp/target/{target}/debug/app.exe"))],
                "for {target}"
            );
        }
    }

    #[test]
    fn workdir_moves_the_reported_outputs() {
        let mut recipe = RustBinRecipe::new("bin", "app");
        recipe.workdir = Some("crates/app".to_string());
        assert_eq!(
            recipe.outputs(&ctx()).unwrap(),
            vec![PathBuf::from("/tmp/crates/app/target/debug/app")]
        );
    }

    #[test]
    fn rust_bin_name_and_package() {
        let r = RustBinRecipe::new("build", "myapp");
        assert_eq!(r.name(), "build");
        assert_eq!(r.package, "myapp");
    }

    #[test]
    fn rust_bin_deps_empty_by_default() {
        let r = RustBinRecipe::new("build", "myapp");
        assert!(r.deps().is_empty());
    }

    #[test]
    fn rust_bin_inputs_always_empty() {
        let r = RustBinRecipe::new("build", "myapp");
        assert!(r.inputs(&ctx()).unwrap().is_empty());
    }

    #[test]
    fn rust_bin_output_path_debug() {
        let r = RustBinRecipe::new("build", "myapp");
        let outputs = r.outputs(&ctx()).unwrap();
        assert_eq!(outputs, vec![PathBuf::from("/tmp/target/debug/myapp")]);
    }

    #[test]
    fn rust_bin_output_path_release() {
        let mut r = RustBinRecipe::new("build", "myapp");
        r.release = true;
        let outputs = r.outputs(&ctx()).unwrap();
        assert_eq!(outputs, vec![PathBuf::from("/tmp/target/release/myapp")]);
    }

    // ── RustLibRecipe ─────────────────────────────────────────────────────────

    #[test]
    fn rust_lib_cache_strategy_is_never() {
        let r = RustLibRecipe::new("lib", "mylib");
        assert_eq!(r.cache_strategy(), CacheStrategy::Never);
    }

    #[test]
    fn rust_lib_inputs_empty() {
        let r = RustLibRecipe::new("lib", "mylib");
        assert!(r.inputs(&ctx()).unwrap().is_empty());
    }

    // ── RustTestRecipe ────────────────────────────────────────────────────────

    #[test]
    fn rust_test_cache_strategy_is_never() {
        let r = RustTestRecipe::new("test", "myapp");
        assert_eq!(r.cache_strategy(), CacheStrategy::Never);
    }

    #[test]
    fn rust_test_outputs_always_empty() {
        let r = RustTestRecipe::new("test", "myapp");
        assert!(r.outputs(&ctx()).unwrap().is_empty());
    }

    #[test]
    fn rust_test_dry_run_returns_without_spawning() {
        let r = RustTestRecipe::new("test", "myapp");
        let mut c = ctx();
        c.dry_run = true;
        let out = r.execute(&c).unwrap();
        assert!(out.stdout.contains("dry-run"));
        assert_eq!(out.duration_ms, 0);
    }

    // ── Cache hit tests ───────────────────────────────────────────────────────

    #[test]
    fn rust_bin_is_not_skipped_by_a_cache_entry() {
        let tmp = tempfile::TempDir::new().unwrap();
        let ctx = BuildContext {
            project_root: tmp.path().to_owned(),
            cache_dir: tmp.path().join(".must/cache"),
            log_dir: tmp.path().join(".must/logs"),
            target: "host".into(),
            profile: "default".into(),
            env: HashMap::new(),
            dry_run: true,
            parallelism: 1,
            cache: None,
        };
        let recipe = RustBinRecipe::new("build", "myapp");
        let key = recipe.cache_key(&ctx).unwrap();
        let cache = must_cache::store::DiskCache::open(&ctx.cache_dir).unwrap();
        cache.store(&key, tmp.path(), &[]).unwrap();
        drop(cache);

        let out = recipe.execute(&ctx).unwrap();
        assert!(!out.from_cache);
        assert_eq!(out.recipe_name, "build");
    }

    #[test]
    fn rust_bin_execute_dry_run_skips_cargo() {
        let tmp = tempfile::TempDir::new().unwrap();
        let ctx = BuildContext {
            project_root: tmp.path().to_owned(),
            cache_dir: tmp.path().join(".must/cache"),
            log_dir: PathBuf::from("/tmp/mustfile-test/logs"),
            target: "host".into(),
            profile: "default".into(),
            env: HashMap::new(),
            dry_run: true,
            parallelism: 1,
            cache: None,
        };
        let r = RustBinRecipe::new("build", "myapp");
        let out = r.execute(&ctx).unwrap();
        assert!(out.stdout.contains("dry-run"));
        assert!(!out.from_cache);
    }

    #[test]
    fn rust_bin_execute_dry_run_with_features() {
        let tmp = tempfile::TempDir::new().unwrap();
        let ctx = BuildContext {
            project_root: tmp.path().to_owned(),
            cache_dir: tmp.path().join(".must/cache"),
            log_dir: PathBuf::from("/tmp/mustfile-test/logs"),
            target: "host".into(),
            profile: "default".into(),
            env: HashMap::new(),
            dry_run: true,
            parallelism: 1,
            cache: None,
        };
        let mut r = RustBinRecipe::new("build", "myapp");
        r.features = vec!["feat-a".into()];
        let out = r.execute(&ctx).unwrap();
        assert!(out.stdout.contains("dry-run"));
    }

    #[test]
    fn rust_bin_execute_dry_run_release() {
        let tmp = tempfile::TempDir::new().unwrap();
        let ctx = BuildContext {
            project_root: tmp.path().to_owned(),
            cache_dir: tmp.path().join(".must/cache"),
            log_dir: PathBuf::from("/tmp/mustfile-test/logs"),
            target: "host".into(),
            profile: "default".into(),
            env: HashMap::new(),
            dry_run: true,
            parallelism: 1,
            cache: None,
        };
        let mut r = RustBinRecipe::new("build", "myapp");
        r.release = true;
        let out = r.execute(&ctx).unwrap();
        assert!(out.stdout.contains("dry-run"));
    }

    #[test]
    fn rust_lib_is_not_skipped_by_a_cache_entry() {
        let tmp = tempfile::TempDir::new().unwrap();
        let ctx = BuildContext {
            project_root: tmp.path().to_owned(),
            cache_dir: tmp.path().join(".must/cache"),
            log_dir: tmp.path().join(".must/logs"),
            target: "host".into(),
            profile: "default".into(),
            env: HashMap::new(),
            dry_run: true,
            parallelism: 1,
            cache: None,
        };
        let recipe = RustLibRecipe::new("lib", "mylib");
        let key = recipe.cache_key(&ctx).unwrap();
        let cache = must_cache::store::DiskCache::open(&ctx.cache_dir).unwrap();
        cache.store(&key, tmp.path(), &[]).unwrap();
        drop(cache);

        let out = recipe.execute(&ctx).unwrap();
        assert!(!out.from_cache);
        assert_eq!(out.recipe_name, "lib");
    }

    #[test]
    fn rust_lib_execute_dry_run() {
        let tmp = tempfile::TempDir::new().unwrap();
        let ctx = BuildContext {
            project_root: tmp.path().to_owned(),
            cache_dir: tmp.path().join(".must/cache"),
            log_dir: PathBuf::from("/tmp/mustfile-test/logs"),
            target: "host".into(),
            profile: "default".into(),
            env: HashMap::new(),
            dry_run: true,
            parallelism: 1,
            cache: None,
        };
        let r = RustLibRecipe::new("lib", "mylib");
        let out = r.execute(&ctx).unwrap();
        assert!(out.stdout.contains("dry-run"));
        assert!(!out.from_cache);
    }

    #[test]
    fn rust_lib_execute_dry_run_with_features_and_release() {
        let tmp = tempfile::TempDir::new().unwrap();
        let ctx = BuildContext {
            project_root: tmp.path().to_owned(),
            cache_dir: tmp.path().join(".must/cache"),
            log_dir: PathBuf::from("/tmp/mustfile-test/logs"),
            target: "host".into(),
            profile: "default".into(),
            env: HashMap::new(),
            dry_run: true,
            parallelism: 1,
            cache: None,
        };
        let mut r = RustLibRecipe::new("lib", "mylib");
        r.features = vec!["feat".into()];
        r.release = true;
        let out = r.execute(&ctx).unwrap();
        assert!(out.stdout.contains("dry-run"));
    }

    #[test]
    fn rust_test_cache_key_includes_filter() {
        let mut r = RustTestRecipe::new("test", "myapp");
        r.test_filter = Some("my_specific_test".to_string());
        let key = r.cache_key(&ctx()).unwrap();
        assert_eq!(key.recipe, "test");
        // Verify that a key without filter differs
        let r2 = RustTestRecipe::new("test", "myapp");
        let key2 = r2.cache_key(&ctx()).unwrap();
        assert_ne!(key.hash, key2.hash, "filter should affect cache key hash");
    }

    #[test]
    fn rust_test_name_deps_inputs() {
        let mut r = RustTestRecipe::new("mytest", "mypkg");
        r.deps = vec!["build".to_string()];
        assert_eq!(r.name(), "mytest");
        assert_eq!(r.deps(), &["build"]);
        assert!(r.inputs(&ctx()).unwrap().is_empty());
        assert!(r.outputs(&ctx()).unwrap().is_empty());
    }

    #[test]
    fn rust_test_dry_run_with_filter() {
        let tmp = tempfile::TempDir::new().unwrap();
        let mut r = RustTestRecipe::new("mytest", "mypkg");
        r.test_filter = Some("specific_test".to_string());
        let mut c = ctx();
        c.project_root = tmp.path().to_owned();
        c.cache_dir = tmp.path().join(".must/cache");
        c.dry_run = true;
        let out = r.execute(&c).unwrap();
        assert!(out.stdout.contains("dry-run"));
        assert!(!out.from_cache);
    }
}
