//! Ce qui est tapé dans la barre : une adresse, ou une recherche.
use tauri::Url;

fn search(engine: &str) -> &'static str {
    match engine {
        "duckduckgo" => "https://duckduckgo.com/",
        "google" => "https://www.google.com/search",
        "qwant" => "https://www.qwant.com/",
        _ => "https://search.brave.com/search",
    }
}

pub fn resolve(text: &str, engine: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    // Seulement le web : ni fichier du PC, ni « javascript: ».
    let web = |text: &str| {
        Url::parse(text).ok().filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
    };
    let lower = text.to_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        if let Some(url) = web(text) {
            return Some(url.into());
        }
    } else if !text.contains(char::is_whitespace) && !text.contains('@') {
        let host = text.split(['/', '?', '#']).next().unwrap_or_default();
        let (name, port) = host.rsplit_once(':').unwrap_or((host, ""));
        let port_ok = port.chars().all(|c| c.is_ascii_digit());
        let local = name.eq_ignore_ascii_case("localhost") || name.parse::<std::net::Ipv4Addr>().is_ok();
        // « exemple.fr » est une adresse, « 3.14 » ou « c'est.. » non.
        let ending = name.rsplit_once('.').is_some_and(|(before, end)| {
            !before.is_empty() && !before.ends_with('.') && end.chars().count() >= 2 && end.chars().all(char::is_alphabetic)
        });
        if port_ok && (local || ending) {
            let scheme = if local { "http" } else { "https" };
            if let Some(url) = web(&format!("{scheme}://{text}")) {
                return Some(url.into());
            }
        }
    }
    Url::parse_with_params(search(engine), [("q", text)]).ok().map(Into::into)
}

#[cfg(test)]
mod tests {
    use super::resolve;

    #[test]
    fn addresses_and_searches() {
        let go = |text| resolve(text, "brave").unwrap();
        assert_eq!(go("youtube.com"), "https://youtube.com/");
        assert_eq!(go("  https://a.fr/b?c=d#e "), "https://a.fr/b?c=d#e");
        assert_eq!(go("HTTP://a.fr"), "http://a.fr/");
        assert_eq!(go("localhost:3000/x"), "http://localhost:3000/x");
        assert_eq!(go("192.168.1.254"), "http://192.168.1.254/");
        assert_eq!(go("été.fr"), "https://xn--t-9fab.fr/");
        for text in ["recette de crêpes", "3.14", "météo", "c'est..", "node.js tuto", "moi@exemple.fr", "a:b"] {
            assert!(go(text).starts_with("https://search.brave.com/search?q="), "{text}");
        }
        for text in ["javascript:alert(1)", "file:///C:/Windows", "data:text/html,x", "edge://settings", "https://"] {
            assert!(go(text).starts_with("https://search.brave.com/search?q="), "{text}");
        }
        assert_eq!(go("a&b=c #d"), "https://search.brave.com/search?q=a%26b%3Dc+%23d");
        assert!(resolve("x", "google").unwrap().starts_with("https://www.google.com/search?q=x"));
        assert_eq!(resolve("  ", "brave"), None);
    }
}
