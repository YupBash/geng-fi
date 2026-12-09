// Geng-fi website. Everything here is optional: without it the page still
// works, it just says "Latest version" and has no copy buttons.
"use strict";

// Shows the latest version next to the download button, from GitHub's API.
// The answer is kept for an hour in this tab so the French and English pages
// don't both ask. Any failure (offline, rate limit) keeps the static text.
(function showVersion() {
  const API = "https://api.github.com/repos/YupBash/geng-fi/releases/latest";
  const KEY = "gengfi-release";
  const HOUR = 60 * 60 * 1000;
  const el = document.getElementById("version");
  if (!el || !window.fetch) return;

  function show(release) {
    const tag = String(release.tag || "").replace(/^v/, "");
    if (!/^\d+(\.\d+){1,3}([-+][0-9A-Za-z.-]+)?$/.test(tag)) return;
    let text = el.dataset.label + " " + tag;
    const date = new Date(release.date);
    if (!isNaN(date)) {
      const lang = document.documentElement.lang || "en";
      text += " (" + date.toLocaleDateString(lang, { day: "numeric", month: "short", year: "numeric" }) + ")";
    }
    el.textContent = text;
  }

  try {
    const saved = JSON.parse(sessionStorage.getItem(KEY));
    if (saved && Date.now() - saved.at < HOUR) {
      show(saved);
      return;
    }
  } catch (e) {
    // No storage (private mode, blocked): ask GitHub.
  }

  fetch(API, { headers: { Accept: "application/vnd.github+json" } })
    .then((r) => (r.ok ? r.json() : Promise.reject(r.status)))
    .then((json) => {
      const release = { tag: json.tag_name, date: json.published_at, at: Date.now() };
      show(release);
      try {
        sessionStorage.setItem(KEY, JSON.stringify(release));
      } catch (e) {
        // Not kept, asked again next time.
      }
    })
    .catch(() => {});
})();

// Copy buttons of the install commands. They stay hidden where the
// clipboard can't be written (old browsers, plain http).
(function copyButtons() {
  const status = document.getElementById("copy-status");
  if (!status || !navigator.clipboard) return;

  function announce(text) {
    status.textContent = "";
    // A new text node, so screen readers announce it even when it repeats.
    window.setTimeout(() => (status.textContent = text), 50);
  }

  function selectText(node) {
    const range = document.createRange();
    range.selectNodeContents(node);
    const selection = window.getSelection();
    selection.removeAllRanges();
    selection.addRange(range);
  }

  document.querySelectorAll("button[data-copy]").forEach((button) => {
    const code = document.getElementById(button.dataset.copy);
    if (!code) return;
    const label = button.textContent;
    let timer = 0;
    button.hidden = false;
    button.addEventListener("click", () => {
      navigator.clipboard.writeText(code.textContent.trim()).then(
        () => {
          button.dataset.done = "";
          button.textContent = status.dataset.doneLabel;
          announce(status.dataset.copied);
          window.clearTimeout(timer);
          timer = window.setTimeout(() => {
            delete button.dataset.done;
            button.textContent = label;
          }, 2000);
        },
        () => {
          selectText(code);
          announce(status.dataset.failed);
        },
      );
    });
  });
})();

// A link to a question (#smartscreen) opens its answer.
(function openLinkedAnswer() {
  function open(id) {
    const target = id && document.getElementById(id);
    if (target && target.tagName === "DETAILS") target.open = true;
  }
  document.addEventListener("click", (event) => {
    const link = event.target.closest && event.target.closest('a[href^="#"]');
    if (link) open(link.getAttribute("href").slice(1));
  });
  open(decodeURIComponent(location.hash.slice(1)));
})();
