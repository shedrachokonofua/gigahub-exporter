fn main() {
    println!("cargo:rustc-env=GIGAHUB_EXPORTER_GIT_REV={}", git_rev());
    println!(
        "cargo:rustc-env=GIGAHUB_EXPORTER_BUILD_VERSION={}",
        env!("CARGO_PKG_VERSION")
    );
}

fn git_rev() -> String {
    std::process::Command::new("git")
        .args(["rev-parse", "--short=12", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}
