importScripts("send.js");
chrome.runtime.onInstalled.addListener(() => {
  chrome.contextMenus.create({
    id: "media", title: korean ? "영상·음원으로 열기" : "Open as media",
    contexts: ["page", "link", "video", "audio"]
  });
  chrome.contextMenus.create({
    id: "file", title: korean ? "원본 파일로 열기" : "Open as original file",
    contexts: ["link", "image", "video", "audio"]
  });
});

chrome.contextMenus.onClicked.addListener(async (info, tab) => {
  const tabId = tab.id;
  try {
    await sendLink(info.linkUrl || info.srcUrl || info.pageUrl, info.menuItemId === "file");
    await chrome.action.setBadgeText({ tabId, text: "" });
    await chrome.action.setTitle({ tabId, title: "Xdownload2" });
  } catch (error) {
    await chrome.action.setBadgeText({ tabId, text: "!" });
    await chrome.action.setTitle({ tabId, title: "Xdownload2 · " + error.message });
  }
});
