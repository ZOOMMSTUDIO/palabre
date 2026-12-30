//! Les idées de recherche du moteur choisi. Ce qui est tapé part chez lui : rien n'est demandé sans accord.
use crate::shield;
use std::{sync::OnceLock, time::Duration};
use tauri::Url;

const MAX: usize = 64 * 1024;

fn service(engine: &str, text: &str) -> Option<Url> {
    let (address, more): (_, &[(&str, &str)]) = match engine {
        "brave" => ("https://search.brave.com/api/suggest", &[]),
        "duckduckgo" => ("https://duckduckgo.com/ac/", &[("type", "list")]),
        "google" => ("https://suggestqueries.google.com/complete/search", &[("client", "firefox"), ("hl", "fr"), ("oe", "utf-8")]),
        _ => return None,
    };
    let mut url = Url::parse_with_params(address, [("q", text)]).ok()?;
    url.query_pairs_mut().extend_pairs(more);
    Some(url)
}

/// Une adresse ou un e-mail n'est pas une recherche : ça reste sur le PC.
fn private(text: &str) -> bool {
    text.contains(['@', '/', '\\']) || text.split_whitespace().any(|word| word.contains("://") || word.starts_with("www."))
}

/// La réponse : [ce qui est tapé, [les idées], …].
fn read(answer: &[u8]) -> Option<Vec<String>> {
    let answer: serde_json::Value = serde_json::from_slice(answer).ok()?;
    let ideas = answer.get(1)?.as_array()?.iter().filter_map(|idea| idea.as_str());
    Some(ideas.filter(|idea| !idea.is_empty()).map(|idea| idea.chars().take(120).collect()).take(8).collect())
}

async fn fetch(text: &str, engine: &str) -> Option<Vec<String>> {
    static CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 100 || private(text) {
        return None;
    }
    let client = CLIENT.get_or_init(|| shield::client(Duration::from_secs(4))).as_ref()?;
    let mut answer = client.get(service(engine, text)?).send().await.ok()?.error_for_status().ok()?;
    let mut data = Vec::new();
    while let Some(part) = answer.chunk().await.ok()? {
        data.extend_from_slice(&part);
        if data.len() > MAX {
            return None;
        }
    }
    read(&data)
}

#[tauri::command]
pub async fn ideas(text: String, engine: String) -> Vec<String> {
    fetch(&text, &engine).await.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ideas_and_keeps_addresses_private() {
        assert_eq!(read(br#"["mete",["meteo","","meteo tours"],[],{"x":1}]"#).unwrap(), ["meteo", "meteo tours"]);
        assert!(read(b"<html>").is_none() && read(b"[]").is_none());
        for text in ["moi@exemple.fr", "https://a.fr/secret", "www.a.fr", r"C:\Users"] {
            assert!(private(text), "{text}");
        }
        assert!(!private("recette de crêpes"));
        assert!(service("brave", "a&b").unwrap().as_str().ends_with("?q=a%26b"));
        assert!(service("google", "é").unwrap().as_str().contains("oe=utf-8"));
        assert!(service("qwant", "a").is_none());
    }
}
