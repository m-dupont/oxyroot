use crate::riofs::{Error, Result};

pub(crate) fn split_dir_path(path: &str) -> Result<Vec<String>> {
    let trimmed = path.trim_matches('/');
    if trimmed.is_empty() {
        return Err(Error::NameContainsSlash(path.to_string()));
    }
    let mut segments = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(Error::NameContainsSlash(path.to_string()));
        }
        segments.push(seg.to_string());
    }
    Ok(segments)
}

pub(crate) fn split_object_path(path: &str) -> Result<(Vec<String>, &str)> {
    let trimmed = path.trim_start_matches('/');
    if trimmed.is_empty() || trimmed.ends_with('/') {
        return Err(Error::NameContainsSlash(path.to_string()));
    }
    let mut parts: Vec<&str> = trimmed.split('/').collect();
    let leaf = match parts.pop() {
        Some(l) => l,
        None => return Err(Error::NameContainsSlash(path.to_string())),
    };
    if leaf.is_empty() || leaf == "." || leaf == ".." {
        return Err(Error::NameContainsSlash(path.to_string()));
    }
    let mut dirs = Vec::with_capacity(parts.len());
    for seg in parts {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(Error::NameContainsSlash(path.to_string()));
        }
        dirs.push(seg.to_string());
    }
    Ok((dirs, leaf))
}
