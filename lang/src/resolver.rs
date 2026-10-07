use crate::features;
use crate::recipe::Recipe;
use anyhow::{bail, Context, Result};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub struct Node {
    pub recipe: Recipe,
    pub path: PathBuf,
    pub deps: Vec<String>,
}

/// Depth-first resolution over the repo dir (<name>/recipe.toml).
/// Returns nodes in install order (dependencies first). Feature-derived
/// extra dependencies are only resolved for the target package; dependencies
/// are built with their default features.
pub fn resolve(
    repo: &Path,
    target: &str,
    enable: &[String],
    disable: &[String],
) -> Result<Vec<Node>> {
    let mut order = Vec::new();
    let mut visited = HashSet::new();
    let mut stack = Vec::new();
    visit(
        repo,
        target,
        enable,
        disable,
        &mut stack,
        &mut visited,
        &mut order,
    )?;
    Ok(order)
}

fn visit(
    repo: &Path,
    name: &str,
    enable: &[String],
    disable: &[String],
    stack: &mut Vec<String>,
    visited: &mut HashSet<String>,
    order: &mut Vec<Node>,
) -> Result<()> {
    if visited.contains(name) {
        return Ok(());
    }
    if stack.iter().any(|n| n == name) {
        bail!(
            "dependency cycle detected: {} -> {}",
            stack.join(" -> "),
            name
        );
    }
    let path = repo.join(name).join("recipe.toml");
    let recipe = Recipe::load(&path).with_context(|| format!("resolving dependency '{}'", name))?;
    if recipe.package.name != name {
        bail!(
            "recipe name mismatch: dir '{}' but package.name is '{}'",
            name,
            recipe.package.name
        );
    }

    stack.push(name.to_string());
    let is_target = stack.len() == 1;
    let mut deps = recipe.all_deps();
    if is_target {
        deps.extend(features::resolve(&recipe, enable, disable)?.extra_dependencies);
    }
    for dep in &deps {
        visit(repo, dep, &[], &[], stack, visited, order)?;
    }
    stack.pop();

    visited.insert(name.to_string());
    order.push(Node { recipe, path, deps });
    Ok(())
}
