use std::path::Path;

/// Where a file is from a directory, with `/` between the parts.
pub fn relative_path(directory: &Path, file: &Path) -> String {
    let mut shared = directory;
    let mut out = String::new();
    while !file.starts_with(shared) {
        let Some(parent) = shared.parent() else {
            break;
        };
        shared = parent;
        out.push_str("../");
    }
    let rest = file.strip_prefix(shared).unwrap_or(file);
    out.push_str(&rest.to_string_lossy().replace('\\', "/"));
    out
}
