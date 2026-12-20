const korean = chrome.i18n.getUILanguage().startsWith("ko");
async function sendLink(url, original) {
  const reply = await chrome.runtime.sendNativeMessage("org.xdownload2.bridge", { url, original });
  if (!reply.ok) throw new Error(korean ? "지원하지 않는 링크" : "Unsupported link");
}
