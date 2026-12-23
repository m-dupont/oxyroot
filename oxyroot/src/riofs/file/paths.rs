use crate::riofs::{Error, Result};

pub(crate) fn split_dir_path(path: &str) -> Result<Vec<String>> {
    let trimmed = path.trim_matches('/');
    if trimmed.is_empty() {
        return Err(Error::InvalidName(format!(
            "name must not contain '/': {path}"
        )));
    }
    let mut segments = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(Error::InvalidName(format!(
                "name must not contain '/': {path}"
            )));
        }
        segments.push(seg.to_string());
    }
    Ok(segments)
}

pub(crate) fn split_object_path(path: &str) -> Result<(Vec<String>, &str)> {
    let trimmed = path.trim_start_matches('/');
    if trimmed.is_empty() || trimmed.ends_with('/') {
        return Err(Error::InvalidName(format!(
            "name must not contain '/': {path}"
        )));
    }
    let mut parts: Vec<&str> = trimmed.split('/').collect();
    let leaf = match parts.pop() {
        Some(l) => l,
        None => {
            return Err(Error::InvalidName(format!(
                "name must not contain '/': {path}"
            )));
        }
    };
    if leaf.is_empty() || leaf == "." || leaf == ".." {
        return Err(Error::InvalidName(format!(
            "name must not contain '/': {path}"
        )));
    }
    let mut dirs = Vec::with_capacity(parts.len());
    for seg in parts {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(Error::InvalidName(format!(
                "name must not contain '/': {path}"
            )));
        }
        dirs.push(seg.to_string());
    }
    Ok((dirs, leaf))
}
