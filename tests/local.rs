//! Per-PC local config: hooks never come from the repository (Fable H5).
mod common;

#[test]
fn hooks_come_only_from_the_local_config() {
    let cfg_dir = tempfile::tempdir().unwrap();
    // SAFETY: this test binary has a single test, so nothing reads the environment concurrently.
    unsafe { std::env::set_var("SEOGO_CONFIG_DIR", cfg_dir.path()) };
    let fx = common::fixture();
    // a pulled seogo.toml adds a hook: it is ignored and reported
    let cfg = fx.read("seogo.toml");
    fx.write("seogo.toml", &format!("{cfg}\n[hooks]\non_change = [\"git\", \"init\", \"pwned\"]\n"));
    let v = seogo::tools::check(&fx.ws).unwrap();
    assert!(v["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("[hooks] in the workspace config is ignored")), "{v}");
    assert!(seogo::local::load(fx.root()).unwrap().hooks.on_change.is_empty());
    // the local file lives outside the workspace and is stable per folder
    let p = seogo::local::path(fx.root());
    assert!(p.starts_with(cfg_dir.path()) && !p.starts_with(fx.root()), "{}", p.display());
    assert_eq!(p, seogo::local::path(fx.root()));
    assert_eq!(v["local_config"], seogo::util::display_path(&p));
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, "[hooks]\non_commit = [\"notify\", \"done\"]\n").unwrap();
    assert_eq!(seogo::local::load(fx.root()).unwrap().hooks.on_commit, vec!["notify", "done"]);
    // a broken local file is an error, not silently ignored
    std::fs::write(&p, "[hooks]\nbad = 1\n").unwrap();
    assert!(seogo::tools::check(&fx.ws).unwrap()["errors"].to_string().contains("local config"));
}
