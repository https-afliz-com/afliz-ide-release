//! Models Ollama has pulled, read straight from its manifest files — no server needed.

use std::path::Path;

#[derive(Debug, Clone)]
pub struct InstalledModel {
    pub name: String,
    pub size_bytes: u64,
}

fn dirs(p: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(p)
        .map(|r| r.flatten().filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false)).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// `<models>/manifests/<registry>/<namespace>/<model>/<tag>`. Library models are `model:tag`, others `namespace/model:tag`.
pub fn installed_ollama_models(models_dir: &Path) -> Vec<InstalledModel> {
    let root = models_dir.join("manifests");
    let mut out = vec![];
    for registry in dirs(&root) {
        for ns in dirs(&root.join(&registry)) {
            for model in dirs(&root.join(&registry).join(&ns)) {
                let dir = root.join(&registry).join(&ns).join(&model);
                let Ok(tags) = std::fs::read_dir(&dir) else { continue };
                for tag in tags.flatten() {
                    let tag = tag.file_name().to_string_lossy().into_owned();
                    let Ok(raw) = std::fs::read_to_string(dir.join(&tag)) else { continue };
                    let Ok(j) = serde_json::from_str::<serde_json::Value>(&raw) else { continue };
                    let size_bytes = j["layers"].as_array().map(|a| a.iter().map(|l| l["size"].as_u64().unwrap_or(0)).sum()).unwrap_or(0);
                    let base = if registry == "registry.ollama.ai" && ns == "library" {
                        model.clone()
                    } else if registry == "registry.ollama.ai" {
                        format!("{ns}/{model}")
                    } else {
                        format!("{registry}/{ns}/{model}")
                    };
                    out.push(InstalledModel { name: format!("{base}:{tag}"), size_bytes });
                }
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// `qwen2.5-coder:7b` → `Qwen2.5-Coder 7B`
pub fn pretty_model_name(tag: &str) -> String {
    let mut it = tag.splitn(2, ':');
    let name = it.next().unwrap_or("");
    let size = it.next();
    let last = name.rsplit('/').next().unwrap_or(name);
    let n = last.split('-').map(crate::util::capitalize).collect::<Vec<_>>().join("-");
    match size {
        Some(s) if s != "latest" => format!("{n} {}", s.to_uppercase()),
        _ => n,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pretty_names() {
        assert_eq!(pretty_model_name("qwen2.5-coder:7b"), "Qwen2.5-Coder 7B");
        assert_eq!(pretty_model_name("library/llama3:latest"), "Llama3");
    }
}
