// Les sites connus, proposés dès les premières lettres. Cette liste est dans l'appli : rien n'est demandé sur Internet.
// Nom | adresse
const list = `YouTube|youtube.com
Google|google.com
Gmail|mail.google.com
Google Maps|maps.google.com
Google Drive|drive.google.com
Google Docs|docs.google.com
Google Traduction|translate.google.com
Google Photos|photos.google.com
Google Agenda|calendar.google.com
Google Classroom|classroom.google.com
Gemini|gemini.google.com
Claude|claude.ai
ChatGPT|chatgpt.com
Mistral|chat.mistral.ai
Perplexity|perplexity.ai
Discord|discord.com/app
Twitch|twitch.tv
Kick|kick.com
Netflix|netflix.com
Disney+|disneyplus.com
Prime Video|primevideo.com
Crunchyroll|crunchyroll.com
ADN|animationdigitalnetwork.com
Dailymotion|dailymotion.com
Vimeo|vimeo.com
TikTok|tiktok.com
Instagram|instagram.com
Facebook|facebook.com
Messenger|messenger.com
X (Twitter)|x.com
Snapchat|web.snapchat.com
WhatsApp|web.whatsapp.com
Telegram|web.telegram.org
Reddit|reddit.com
Pinterest|pinterest.fr
LinkedIn|linkedin.com
Threads|threads.net
Bluesky|bsky.app
BeReal|bereal.com
Spotify|open.spotify.com
Deezer|deezer.com
SoundCloud|soundcloud.com
YouTube Music|music.youtube.com
Apple Music|music.apple.com
Genius|genius.com
Steam|store.steampowered.com
Epic Games|store.epicgames.com
Roblox|roblox.com
Minecraft|minecraft.net
NameMC|namemc.com
CurseForge|curseforge.com
Modrinth|modrinth.com
Nintendo|nintendo.com
PlayStation|playstation.com
Xbox|xbox.com
Riot Games|riotgames.com
Chess.com|chess.com
Lichess|lichess.org
Itch.io|itch.io
Instant Gaming|instant-gaming.com
Jeuxvideo.com|jeuxvideo.com
Wikipédia|fr.wikipedia.org
Amazon|amazon.fr
Leboncoin|leboncoin.fr
Vinted|vinted.fr
eBay|ebay.fr
AliExpress|aliexpress.com
Temu|temu.com
Shein|fr.shein.com
Cdiscount|cdiscount.com
Fnac|fnac.com
Darty|darty.com
Boulanger|boulanger.com
LDLC|ldlc.com
Decathlon|decathlon.fr
IKEA|ikea.com
Zalando|zalando.fr
Carrefour|carrefour.fr
PayPal|paypal.com
SNCF Connect|sncf-connect.com
Blablacar|blablacar.fr
Airbnb|airbnb.fr
Booking|booking.com
Uber Eats|ubereats.com
Deliveroo|deliveroo.fr
Météo-France|meteofrance.com
Le Monde|lemonde.fr
Le Figaro|lefigaro.fr
20 Minutes|20minutes.fr
Franceinfo|francetvinfo.fr
L'Équipe|lequipe.fr
TF1+|tf1.fr
France.tv|france.tv
M6+|m6.fr
Arte|arte.tv
Molotov|molotov.tv
Allociné|allocine.fr
Marmiton|marmiton.org
Doctolib|doctolib.fr
Ameli|ameli.fr
CAF|caf.fr
Impôts|impots.gouv.fr
Service-Public|service-public.fr
La Poste|laposte.fr
Parcoursup|parcoursup.fr
Pronote|index-education.com
École Directe|ecoledirecte.com
Pix|pix.fr
Kartable|kartable.fr
Duolingo|duolingo.com
DeepL|deepl.com
WordReference|wordreference.com
Outlook|outlook.live.com
OneDrive|onedrive.live.com
Microsoft 365|office.com
Yahoo|fr.yahoo.com
Proton Mail|mail.proton.me
Orange|orange.fr
Free|free.fr
SFR|sfr.fr
Bouygues Telecom|bouyguestelecom.fr
GitHub|github.com
GitLab|gitlab.com
Stack Overflow|stackoverflow.com
MDN|developer.mozilla.org
npm|npmjs.com
CodePen|codepen.io
Canva|canva.com
Figma|figma.com
Adobe|adobe.com
Photopea|photopea.com
Notion|notion.so
Trello|trello.com
Dropbox|dropbox.com
WeTransfer|wetransfer.com
Speedtest|speedtest.net
Apple|apple.com
Microsoft|microsoft.com
Samsung|samsung.com
DuckDuckGo|duckduckgo.com
Brave Search|search.brave.com
Qwant|qwant.com`;
export const sites = list.split("\n").map((line) => {
  const [title, address] = line.split("|");
  return { title, url: `https://${address}${address.includes("/") ? "" : "/"}` };
});
