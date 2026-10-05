use crate::recipe::Recipe;
use anyhow::Result;
use std::collections::BTreeSet;

pub struct ResolvedFeatures {
    pub enabled: Vec<String>,
    pub extra_dependencies: Vec<String>,
    pub flags: String,
}

/// Compute the effective features of a recipe. Unknown names in `enable` are
/// ignored silently (config-level global features rarely exist in every
/// recipe); CLI-provided names are validated by the caller in main.rs.
pub fn resolve(recipe: &Recipe, enable: &[String], disable: &[String]) -> Result<ResolvedFeatures> {
    let mut enabled: BTreeSet<String> = recipe.features.default.iter().cloned().collect();

    for f in enable {
        enabled.insert(f.clone());
    }
    for f in disable {
        enabled.remove(f);
    }

    // Keep only features the recipe actually declares; unknown names (e.g.
    // global config features irrelevant to this recipe) are ignored.
    let enabled: Vec<String> = enabled
        .into_iter()
        .filter(|f| recipe.features.flags.contains_key(f))
        .collect();

    let mut extra_dependencies = Vec::new();
    let mut configure = Vec::new();
    for name in &enabled {
        if let Some(feature) = recipe.features.flags.get(name) {
            extra_dependencies.extend(feature.dependencies.iter().cloned());
            if let Some(c) = &feature.configure {
                configure.push(c.clone());
            }
        }
    }

    Ok(ResolvedFeatures {
        enabled,
        extra_dependencies,
        flags: configure.join(" "),
    })
}

#[cfg(test)]
mod tests {
    use crate::recipe::Recipe;

    fn recipe() -> Recipe {
        toml::from_str(
            r#"
[package]
name = "x"
version = "1"
description = "d"
license = "MIT"
[build]
steps = ["true"]
[features]
default = ["a"]
a = { configure = "--with-a" }
b = { configure = "--with-b" }
"#,
        )
        .unwrap()
    }

    #[test]
    fn defaults_enable_disable_and_unknown_names() {
        let r = recipe();
        let f = super::resolve(&r, &[], &[]).unwrap();
        assert_eq!(f.flags, "--with-a");
        let f = super::resolve(&r, &["b".into()], &[]).unwrap();
        assert!(f.flags.contains("--with-a") && f.flags.contains("--with-b"));
        let f = super::resolve(&r, &[], &["a".into()]).unwrap();
        assert_eq!(f.flags, "");
        // names the recipe does not declare (global config features) are ignored
        assert!(super::resolve(&r, &["hardened".into()], &[]).is_ok());
    }
}
