// Runs only in the active tab after the user opens the extension.
function pageMedia() {
  const urls = new Set();
  const add = value => {
    if (/^https?:\/\//i.test(value)) urls.add(value);
  };
  for (const node of document.querySelectorAll("video, audio, video source, audio source")) {
    add(node.currentSrc);
    add(node.src);
  }
  for (const entry of performance.getEntriesByType("resource")) {
    if (/\.(m3u8|mpd|mp4|webm|m4a|mp3|ogg)(?:[?#]|$)/i.test(entry.name)) add(entry.name);
  }
  return [...urls];
}

const statusLine = document.getElementById("status");
async function openMedia(url) {
  try {
    await sendLink(url, false);
    window.close();
  } catch (error) {
    statusLine.textContent = error.message;
  }
}

async function populate() {
  document.documentElement.lang = korean ? "ko" : "en";
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  if (!tab || !/^https?:\/\//i.test(tab.url || "")) {
    statusLine.textContent = korean ? "웹페이지에서 열어 주세요." : "Open this on a web page.";
    return;
  }
  const page = document.getElementById("page");
  page.hidden = false;
  page.textContent = korean ? "이 페이지를 앱에서 열기" : "Open this page in the app";
  page.onclick = () => openMedia(tab.url);
  const [{ result }] = await chrome.scripting.executeScript({ target: { tabId: tab.id }, func: pageMedia });
  const media = document.getElementById("media");
  for (const url of result) {
    const parsed = new URL(url);
    const button = document.createElement("button");
    const name = document.createElement("span");
    const host = document.createElement("small");
    name.textContent = parsed.pathname.split("/").pop() || parsed.hostname;
    host.textContent = parsed.host;
    button.title = url;
    button.append(name, host);
    button.onclick = () => openMedia(url);
    media.append(button);
  }
  if (!result.length) statusLine.textContent = korean ? "이 페이지에서 미디어를 찾지 못했습니다." : "No media found on this page.";
}
populate().catch(error => { statusLine.textContent = error.message; });
