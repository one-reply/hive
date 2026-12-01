//! Package manager selection from a manifest and adjacent lockfiles.
pub(crate) const LOCKS: &[(&str, &str)] = &[
    ("pnpm-lock.yaml", "pnpm"),
    ("yarn.lock", "yarn"),
    ("bun.lock", "bun"),
    ("bun.lockb", "bun"),
    ("npm-shrinkwrap.json", "npm"),
    ("package-lock.json", "npm"),
];

/// Select the declared package manager, a lockfile's manager, or npm by default.
pub fn detect_manager<'a>(declared: Option<&'a str>, files: &[&str]) -> &'a str {
    declared
        .and_then(|s| s.split('@').next())
        .filter(|s| matches!(*s, "npm" | "pnpm" | "yarn" | "bun"))
        .or_else(|| {
            LOCKS
                .iter()
                .find(|(file, _)| files.contains(file))
                .map(|(_, m)| *m)
        })
        .unwrap_or("npm")
}
