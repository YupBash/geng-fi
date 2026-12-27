// "Listen on Geng-fi" page. What to open is after the # of the address, so it never reaches a server.
// The link was written by a stranger: only values in the exact expected form are used (same rules as
// crates/gengfi-model/src/listen.rs), and the app itself asks before playing or joining anything.
"use strict";

const TEXTS = {
  en: {},
  fr: {
    title: "Écouter sur Geng-fi",
    song: "Ce lien ouvre une chanson dans l'application Geng-fi.",
    room: "Écoute cette chanson seul, ou en même temps que {name}. Geng-fi te demande lequel des deux.",
    friend: "la personne qui partage",
    bad: "Ce lien est incomplet ou abîmé. Demande à la personne de le renvoyer.",
    open: "Ouvrir dans Geng-fi",
    get: "Installer Geng-fi",
    ytm: "Écouter sur YouTube Music",
    hint: "Rien ne se passe ? Il faut d'abord installer Geng-fi, dans sa dernière version.",
  },
};
const EN = {
  title: "Listen on Geng-fi",
  song: "This link opens a song in the Geng-fi app.",
  room: "Listen to this song on your own, or at the same time as {name}. Geng-fi asks you which.",
  friend: "the person sharing it",
  bad: "This link is incomplete or damaged. Ask for it again.",
  open: "Open in Geng-fi",
  get: "Get Geng-fi",
  ytm: "Play on YouTube Music",
  hint: "Nothing happens? Geng-fi has to be installed first, in its latest version.",
};
const FORMS = {
  v: /^[A-Za-z0-9_-]{11}$/,
  t: /^[0-9]{1,5}$/,
  r: /^(?!api\.)[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.[0-9a-f]{32}$/,
};

/** Reads the fields; null when the link leads nowhere or holds an unexpected value. */
function read(hash) {
  const out = {};
  if (hash.length > 1024) return null;
  for (const pair of hash.replace(/^#/, "").split("&")) {
    if (!pair) continue;
    const at = pair.indexOf("=");
    const name = pair.slice(0, at);
    const value = pair.slice(at + 1);
    if (at < 1 || name in out) return null;
    if (Object.hasOwn(FORMS, name)) {
      if (!FORMS[name].test(value)) return null;
      out[name] = value;
    } else if (name === "n") {
      try {
        out.n = decodeURIComponent(value).replace(/[\p{C}\u2028\u2029]/gu, "").trim().slice(0, 32);
      } catch {
        return null;
      }
    }
  }
  return out.v || out.r ? out : null;
}

function show() {
  const fr = (navigator.language || "").toLowerCase().startsWith("fr");
  const t = { ...EN, ...(fr ? TEXTS.fr : TEXTS.en) };
  const $ = (id) => document.getElementById(id);
  const link = read(location.hash);
  document.documentElement.lang = fr ? "fr" : "en";
  document.title = t.title;
  $("title").textContent = t.title;
  $("text").textContent = !link ? t.bad : link.r ? t.room.replace("{name}", () => link.n || t.friend) : t.song;
  for (const id of ["open", "get", "ytm", "hint"]) $(id).textContent = t[id];
  $("get").href = fr ? "../fr/#install" : "../#install";
  $("actions").hidden = !link;
  $("more").hidden = false;
  $("hint").hidden = true;
  $("ytm").hidden = !link?.v;
  $("cover").hidden = true;
  if (!link) return;
  const fields = ["v", "t", "r"].filter((k) => link[k]).map((k) => `${k}=${link[k]}`);
  if (link.r && link.n) fields.push(`n=${encodeURIComponent(link.n)}`);
  $("open").href = `gengfi://listen?${fields.join("&")}`;
  if (link.v) {
    $("ytm").href = `https://music.youtube.com/watch?v=${link.v}`;
    $("cover").onload = () => ($("cover").hidden = false);
    $("cover").src = `https://i.ytimg.com/vi/${link.v}/hqdefault.jpg`;
  }
}

const $open = document.getElementById("open");
$open.addEventListener("click", () => {
  setTimeout(() => (document.getElementById("hint").hidden = false), 1500);
});
// The app opens by itself (the browser may ask first, once); the button stays for browsers that
// only allow it after a click.
function start() {
  show();
  if ($open.hasAttribute("href") && !document.getElementById("actions").hidden) {
    location.href = $open.href;
    setTimeout(() => (document.getElementById("hint").hidden = false), 2500);
  }
}
addEventListener("hashchange", start);
start();
