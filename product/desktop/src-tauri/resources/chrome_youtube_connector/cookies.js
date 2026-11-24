// Keep only unpartitioned YouTube cookies understood by the app's existing JSON importer.
export function youtubeCookieExport(cookies, nowSeconds = Date.now() / 1000) {
  const rows = cookies.filter((cookie) => {
    const domain = typeof cookie.domain === "string" ? cookie.domain.replace(/^\./, "").toLowerCase() : "";
    return (domain === "youtube.com" || domain.endsWith(".youtube.com"))
      && !cookie.partitionKey
      && typeof cookie.name === "string" && cookie.name.length > 0
      && typeof cookie.value === "string" && cookie.value.length > 0
      && (cookie.session || (Number.isFinite(cookie.expirationDate) && cookie.expirationDate > nowSeconds));
  }).map(({ domain, path, name, value, secure, httpOnly, hostOnly, session, expirationDate }) => ({
    domain, path: path || "/", name, value, secure: Boolean(secure), httpOnly: Boolean(httpOnly),
    hostOnly: Boolean(hostOnly), session: Boolean(session),
    ...(session ? {} : { expirationDate }),
  }));
  if (!rows.some((cookie) => ["SAPISID", "__Secure-1PAPISID", "__Secure-3PAPISID", "SID", "__Secure-1PSID", "__Secure-3PSID"].includes(cookie.name))) {
    throw new Error("No signed-in YouTube session was found. Sign into YouTube in this Chrome profile and retry.");
  }
  return JSON.stringify(rows, null, 2);
}
