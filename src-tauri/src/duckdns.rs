//! DuckDNS donne un nom fixe à ce PC, même quand l'adresse de la box change.
use std::time::Duration;
use tokio_rustls::rustls::crypto::ring;

/// Accepte « mon-nom », « mon-nom.duckdns.org » ou le lien complet. Vide : pas d'adresse.
pub fn name(text: &str) -> Result<String, String> {
    let name = text.trim().to_lowercase();
    let name = name.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/');
    let name = name.strip_suffix(".duckdns.org").unwrap_or(name);
    if name.len() <= 63 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        Ok(name.into())
    } else {
        Err("Ce nom DuckDNS n'est pas valable. Exemple : mon-nom".into())
    }
}

/// Sans adresse donnée, DuckDNS prend celle d'où vient la demande : celle de la box.
pub async fn update(name: &str, token: &str) -> Result<(), String> {
    const OFF: &str = "DuckDNS ne répond pas. Palabre réessaie tout seul.";
    #[allow(deprecated)]
    let _ = ring::default_provider().install_default();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .https_only(true)
        .build()
        .map_err(|_| OFF)?;
    let url = tauri::Url::parse_with_params(
        "https://www.duckdns.org/update",
        [("domains", name), ("token", token), ("ip", "")],
    )
    .map_err(|_| OFF)?;
    // Pas de détail dans l'erreur : l'adresse demandée contient le jeton.
    let reply = client.get(url).send().await.map_err(|_| OFF)?.text().await.map_err(|_| OFF)?;
    match reply.trim() {
        "OK" => Ok(()),
        "KO" => Err("DuckDNS refuse : vérifie le nom et le jeton.".into()),
        _ => Err(OFF.into()),
    }
}
