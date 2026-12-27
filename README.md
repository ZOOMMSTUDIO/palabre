# Palabre

Une appli de discussion privée entre amis, pour Windows.

## Installer

Télécharge le fichier qui finit par `setup.exe` dans la dernière version publiée (« Releases »). Les mises à jour se font ensuite dans l'appli.

## Discuter

Une personne héberge : son Palabre fait aussi serveur, et garde les comptes et les messages sur son PC. Les autres le rejoignent avec son invitation et son mot de passe d'accès. Les échanges sont chiffrés entre chaque appli et le serveur, qui peut lire les messages.

- Le serveur n'écoute que ce PC tant que la personne qui héberge n'a pas choisi « Mes amis aussi » dans « Mon serveur ». Il faut alors un nom DuckDNS et un port redirigé sur la box.
- `src-tauri/src/server.rs` : le serveur.
- `src-tauri/src/db.rs` : les comptes, les profils, les amis et les messages.
- `src-tauri/src/link.rs` et `net.rs` : la connexion chiffrée au serveur.
- `src/talk.ts` : les écrans. La place des blocs se change dans `.talk`, au même endroit de `src/styles.css`.

Tests du serveur : `cargo test` dans `src-tauri`.

## Publier une nouvelle version

Une fois les changements enregistrés avec Git :

    npm run publier

Le numéro de version augmente tout seul, puis GitHub fabrique, signe et publie la mise à jour.

La clé privée de signature et son mot de passe ne doivent jamais être mis dans ce dépôt.
