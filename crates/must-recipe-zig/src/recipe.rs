use must_cache::hash::compute_hash;
use must_core::{
    BuildContext, CacheKey, CacheStrategy, Error, Recipe, RecipeOutput, Result, display_args,
    run_command,
};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

fn zig_os(part: &str) -> Option<&str> {
    match part {
        "darwin" => Some("macos"),
        "unknown" | "none" => Some("freestanding"),
        "macabi" | "maccatalyst" => Some("maccatalyst"),
        "xros" | "visionos" => Some("visionos"),
        "linux" | "windows" | "macos" | "ios" | "tvos" | "watchos" | "driverkit" | "fuchsia"
        | "haiku" | "hurd" | "illumos" | "serenity" | "plan9" | "rtems" | "hermit" | "managarm"
        | "contiki" | "dragonfly" | "freebsd" | "netbsd" | "openbsd" | "uefi" | "emscripten"
        | "wasi" | "freestanding" | "amdhsa" | "amdpal" | "cuda" | "mesa3d" | "nvcl" | "opencl"
        | "opengl" | "vulkan" | "3ds" | "wiiu" | "switch" | "gba" | "psx" | "ps3" | "ps4"
        | "ps5" | "psp" | "vita" | "tios" | "ashetos" => Some(part),
        _ => None,
    }
}

fn zig_abi(part: &str) -> Option<&str> {
    match part {
        "unknown" => None,
        "elf" => Some("none"),
        "sim" => Some("simulator"),
        other => Some(other),
    }
}

fn zig_target(target: &str) -> String {
    let parts: Vec<&str> = target.split('-').collect();
    let systems: Vec<(usize, &str)> = (1..parts.len())
        .filter_map(|i| zig_os(parts[i]).map(|os| (i, os)))
        .collect();
    let Some((index, os)) = systems
        .iter()
        .rev()
        .find(|(_, os)| *os != "freestanding")
        .or(systems.last())
    else {
        return target.to_string();
    };
    match parts.get(*index + 1).and_then(|abi| zig_abi(abi)) {
        Some(abi) => format!("{}-{os}-{abi}", parts[0]),
        None => format!("{}-{os}", parts[0]),
    }
}

fn target_args(ctx: &BuildContext) -> Vec<String> {
    if ctx.target == "host" {
        Vec::new()
    } else {
        vec![format!("-Dtarget={}", zig_target(&ctx.target))]
    }
}

fn run_cmd(
    args: &[String],
    ctx: &BuildContext,
    extra_env: &HashMap<String, String>,
) -> Result<RecipeOutput> {
    let start = Instant::now();
    let mut cmd = Command::new("zig");
    for arg in args {
        cmd.arg(arg);
    }
    cmd.current_dir(&ctx.project_root);
    cmd.env_clear();
    for (k, v) in &ctx.env {
        cmd.env(k, v);
    }
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let out = run_command(
        &mut cmd,
        "zig",
        "Install Zig: https://ziglang.org/learn/getting-started/",
    )?;
    let duration_ms = start.elapsed().as_millis() as u64;

    if !out.status.success() {
        return Err(Error::RecipeFailed {
            name: "zig".to_string(),
            code: out.status.code().unwrap_or(-1),
            stderr: out.stderr,
        });
    }
    Ok(RecipeOutput {
        recipe_name: "zig".to_string(),
        from_cache: false,
        outputs: Vec::new(),
        stdout: out.stdout,
        stderr: out.stderr,
        duration_ms,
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
    let hash = compute_hash(recipe_name, recipe_type, &[], &env_btree, "", extra_flags);
    CacheKey {
        recipe: recipe_name.to_string(),
        target: ctx.target.clone(),
        profile: ctx.profile.clone(),
        hash,
    }
}

// ── ZigBinRecipe ─────────────────────────────────────────────────────────────

pub struct ZigBinRecipe {
    pub name: String,
    pub deps: Vec<String>,
    pub package: String,
    pub env: HashMap<String, String>,
}

impl ZigBinRecipe {
    pub fn new(name: impl Into<String>, package: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            deps: Vec::new(),
            package: package.into(),
            env: HashMap::new(),
        }
    }
}

impl Recipe for ZigBinRecipe {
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
        Ok(make_cache_key(
            &self.name, "zig-bin", ctx, &self.env, &flags,
        ))
    }

    fn execute(&self, ctx: &BuildContext) -> Result<RecipeOutput> {
        let mut args = vec![
            "build".to_string(),
            self.package.clone(),
            "-Doptimize=ReleaseSafe".to_string(),
        ];
        args.extend(target_args(ctx));
        if ctx.dry_run {
            return Ok(RecipeOutput {
                recipe_name: self.name.clone(),
                from_cache: false,
                outputs: Vec::new(),
                stdout: format!("[dry-run] zig {}", display_args(&args)),
                stderr: String::new(),
                duration_ms: 0,
            });
        }
        let mut result = run_cmd(&args, ctx, &self.env)?;
        result.recipe_name = self.name.clone();
        Ok(result)
    }
}

// ── ZigTestRecipe ────────────────────────────────────────────────────────────

pub struct ZigTestRecipe {
    pub name: String,
    pub deps: Vec<String>,
    pub package: String,
    pub env: HashMap<String, String>,
}

impl ZigTestRecipe {
    pub fn new(name: impl Into<String>, package: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            deps: Vec::new(),
            package: package.into(),
            env: HashMap::new(),
        }
    }
}

impl Recipe for ZigTestRecipe {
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
        Ok(make_cache_key(
            &self.name, "zig-test", ctx, &self.env, &flags,
        ))
    }

    fn execute(&self, ctx: &BuildContext) -> Result<RecipeOutput> {
        let mut args = vec!["build".to_string(), "test".to_string()];
        args.extend(target_args(ctx));
        if ctx.dry_run {
            return Ok(RecipeOutput {
                recipe_name: self.name.clone(),
                from_cache: false,
                outputs: vec![],
                stdout: format!("[dry-run] zig {}", display_args(&args)),
                stderr: String::new(),
                duration_ms: 0,
            });
        }
        let mut result = run_cmd(&args, ctx, &self.env)?;
        result.recipe_name = self.name.clone();
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use must_core::Cache;
    use must_core::Recipe;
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

    const LLVM_TRIPLES: &[(&str, &str)] = &[
        ("aarch64-unknown-linux-gnu", "aarch64-linux-gnu"),
        ("x86_64-pc-windows-msvc", "x86_64-windows-msvc"),
        ("x86_64-apple-darwin", "x86_64-macos"),
        ("aarch64-linux-gnu", "aarch64-linux-gnu"),
        ("aarch64-apple-ios", "aarch64-ios"),
        ("aarch64-apple-ios-sim", "aarch64-ios-simulator"),
        ("wasm32-unknown-unknown", "wasm32-freestanding"),
        ("wasm32-unknown-wasi", "wasm32-wasi"),
        ("x86_64-unknown-none", "x86_64-freestanding"),
        ("riscv32-unknown-none-elf", "riscv32-freestanding-none"),
        ("x86_64-unknown-fuchsia", "x86_64-fuchsia"),
        ("wasm32-unknown-emscripten", "wasm32-emscripten"),
        ("aarch64-apple-tvos", "aarch64-tvos"),
        ("aarch64-apple-tvos-sim", "aarch64-tvos-simulator"),
        ("aarch64-apple-watchos", "aarch64-watchos"),
        ("aarch64-apple-xros", "aarch64-visionos"),
        ("x86_64-apple-ios-macabi", "x86_64-maccatalyst"),
        ("aarch64-apple-driverkit", "aarch64-driverkit"),
        ("x86_64-unknown-haiku", "x86_64-haiku"),
        ("x86_64-unknown-illumos", "x86_64-illumos"),
        ("x86_64-unknown-dragonfly", "x86_64-dragonfly"),
        ("x86_64-unknown-uefi", "x86_64-uefi"),
        ("aarch64-unknown-linux-android", "aarch64-linux-android"),
        ("aarch64-unknown-linux-ohos", "aarch64-linux-ohos"),
        ("amdgcn-amd-amdhsa", "amdgcn-amdhsa"),
        ("nvptx64-nvidia-cuda", "nvptx64-cuda"),
        ("x86_64-unknown-hurd", "x86_64-hurd"),
        ("arm-unknown-linux-gnueabihf", "arm-linux-gnueabihf"),
        ("riscv64-unknown-linux-musl", "riscv64-linux-musl"),
        ("x86_64-unknown-linux-gnux32", "x86_64-linux-gnux32"),
        ("x86_64-unknown-linux-none", "x86_64-linux-none"),
    ];

    const ZIG_OPERATING_SYSTEMS: &[&str] = &[
        "freestanding",
        "contiki",
        "fuchsia",
        "hermit",
        "managarm",
        "haiku",
        "hurd",
        "illumos",
        "linux",
        "plan9",
        "rtems",
        "serenity",
        "dragonfly",
        "freebsd",
        "netbsd",
        "openbsd",
        "driverkit",
        "ios",
        "maccatalyst",
        "macos",
        "tvos",
        "visionos",
        "watchos",
        "windows",
        "uefi",
        "3ds",
        "wiiu",
        "switch",
        "gba",
        "psx",
        "ps3",
        "ps4",
        "ps5",
        "psp",
        "vita",
        "emscripten",
        "wasi",
        "amdhsa",
        "amdpal",
        "cuda",
        "mesa3d",
        "nvcl",
        "opencl",
        "opengl",
        "vulkan",
        "tios",
        "ashetos",
    ];

    #[test]
    fn llvm_triples_are_rewritten_in_zig_syntax() {
        for &(llvm, zig) in LLVM_TRIPLES {
            assert_eq!(zig_target(llvm), zig, "for {llvm}");
        }
    }

    #[test]
    fn targets_without_an_operating_system_zig_names_are_left_as_written() {
        for target in ["x86_64-pc-solaris", "x86_64-elf", "x86_64", "host"] {
            assert_eq!(zig_target(target), target);
        }
    }

    #[test]
    fn every_operating_system_zig_names_is_recognised() {
        for os in ZIG_OPERATING_SYSTEMS {
            assert_eq!(zig_os(os), Some(*os), "{os}");
        }
        for (llvm, zig) in [
            ("darwin", "macos"),
            ("unknown", "freestanding"),
            ("none", "freestanding"),
            ("xros", "visionos"),
            ("macabi", "maccatalyst"),
        ] {
            assert_eq!(zig_os(llvm), Some(zig), "{llvm}");
        }
        assert_eq!(zig_os("gnu"), None, "an ABI is not an operating system");
    }

    #[test]
    fn rewritten_targets_are_understood_by_zig() {
        let tmp = tempfile::TempDir::new().unwrap();
        let source = tmp.path().join("empty.zig");
        std::fs::write(&source, "pub fn main() void {}\n").unwrap();
        let mut built_one = false;
        let mut last_stderr = String::new();
        for (llvm, _) in LLVM_TRIPLES {
            let zig = zig_target(llvm);
            let output = Command::new("zig")
                .args(["build-exe", "-target", &zig, "-fno-emit-bin"])
                .arg(&source)
                .output();
            let output = match output {
                Ok(output) => output,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    eprintln!(
                        "skipping rewritten_targets_are_understood_by_zig: zig not installed"
                    );
                    return;
                }
                Err(e) => panic!("could not run zig: {e}"),
            };
            last_stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            assert!(
                !last_stderr.contains("unable to parse target query"),
                "zig does not understand {llvm} -> {zig}:\n{last_stderr}"
            );
            built_one |= output.status.success();
        }
        assert!(
            built_one,
            "zig built none of the targets, so parsing them proves little:\n{last_stderr}"
        );
    }

    #[test]
    fn target_is_passed_to_zig_build() {
        let mut c = ctx();
        c.target = "x86_64-pc-windows-msvc".to_string();
        c.dry_run = true;
        let out = ZigBinRecipe::new("bin", "src/main.zig")
            .execute(&c)
            .unwrap();
        assert_eq!(
            out.stdout,
            "[dry-run] zig build src/main.zig -Doptimize=ReleaseSafe -Dtarget=x86_64-windows-msvc"
        );
        let out = ZigTestRecipe::new("test", ".").execute(&c).unwrap();
        assert_eq!(
            out.stdout,
            "[dry-run] zig build test -Dtarget=x86_64-windows-msvc"
        );
    }

    #[test]
    fn host_target_keeps_the_zig_command_unchanged() {
        let mut c = ctx();
        c.dry_run = true;
        let out = ZigBinRecipe::new("bin", "src/main.zig")
            .execute(&c)
            .unwrap();
        assert_eq!(
            out.stdout,
            "[dry-run] zig build src/main.zig -Doptimize=ReleaseSafe"
        );
    }

    #[test]
    fn zig_bin_cache_strategy_is_never() {
        let r = ZigBinRecipe::new("build", ".");
        assert_eq!(r.cache_strategy(), CacheStrategy::Never);
    }

    #[test]
    fn zig_bin_name_and_package() {
        let r = ZigBinRecipe::new("build", "myapp");
        assert_eq!(r.name(), "build");
        assert_eq!(r.package, "myapp");
    }

    #[test]
    fn zig_bin_dry_run() {
        let r = ZigBinRecipe::new("build", ".");
        let mut c = ctx();
        c.dry_run = true;
        let out = r.execute(&c).unwrap();
        assert!(out.stdout.contains("dry-run"));
        assert!(out.stdout.contains("zig build"));
    }

    #[test]
    fn zig_bin_is_not_skipped_by_a_cache_entry() {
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
        let recipe = ZigBinRecipe::new("build", ".");
        let key = recipe.cache_key(&ctx).unwrap();
        let cache = must_cache::store::DiskCache::open(&ctx.cache_dir).unwrap();
        cache.store(&key, tmp.path(), &[]).unwrap();
        drop(cache);

        let out = recipe.execute(&ctx).unwrap();
        assert!(!out.from_cache);
        assert_eq!(out.recipe_name, "build");
    }

    #[test]
    fn zig_test_cache_strategy_is_never() {
        let r = ZigTestRecipe::new("test", ".");
        assert_eq!(r.cache_strategy(), CacheStrategy::Never);
    }

    #[test]
    fn zig_test_dry_run() {
        let r = ZigTestRecipe::new("test", ".");
        let mut c = ctx();
        c.dry_run = true;
        let out = r.execute(&c).unwrap();
        assert!(out.stdout.contains("dry-run"));
        assert!(out.stdout.contains("zig build test"));
    }

    #[test]
    fn zig_bin_deps_empty() {
        let r = ZigBinRecipe::new("build", ".");
        assert!(r.deps().is_empty());
    }

    #[test]
    fn zig_bin_inputs_outputs_empty() {
        let r = ZigBinRecipe::new("build", ".");
        assert!(r.inputs(&ctx()).unwrap().is_empty());
        assert!(r.outputs(&ctx()).unwrap().is_empty());
    }

    #[test]
    fn zig_bin_cache_key_differs_by_package() {
        let r1 = ZigBinRecipe::new("r", "app-a");
        let r2 = ZigBinRecipe::new("r", "app-b");
        assert_ne!(
            r1.cache_key(&ctx()).unwrap().hash,
            r2.cache_key(&ctx()).unwrap().hash
        );
    }

    #[test]
    fn zig_test_name_and_package() {
        let r = ZigTestRecipe::new("test", "src/main.zig");
        assert_eq!(r.name(), "test");
        assert_eq!(r.package, "src/main.zig");
    }

    #[test]
    fn zig_test_inputs_outputs_empty() {
        let r = ZigTestRecipe::new("test", ".");
        assert!(r.inputs(&ctx()).unwrap().is_empty());
        assert!(r.outputs(&ctx()).unwrap().is_empty());
    }

    #[test]
    fn zig_bin_tool_not_found() {
        let tmp = tempfile::TempDir::new().unwrap();
        let ctx = BuildContext {
            project_root: tmp.path().to_owned(),
            cache_dir: tmp.path().join(".must/cache"),
            log_dir: PathBuf::from("/tmp/mustfile-test/logs"),
            target: "host".into(),
            profile: "default".into(),
            env: HashMap::new(),
            dry_run: false,
            parallelism: 1,
            cache: None,
        };
        let r = ZigBinRecipe::new("build", ".");
        assert!(r.execute(&ctx).is_err());
    }

    #[test]
    fn zig_bin_dry_run_with_named_package() {
        let r = ZigBinRecipe::new("build", "myapp");
        let mut c = ctx();
        c.dry_run = true;
        let out = r.execute(&c).unwrap();
        assert!(out.stdout.contains("myapp"));
        assert!(out.stdout.contains("ReleaseSafe"));
    }
}
