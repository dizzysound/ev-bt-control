const LOOPBACK = new Set(["127.0.0.1", "localhost", "[::1]"]);

// Default is loopback. A remote server needs https, because the API token travels in a header.
export function apiBase(raw) {
  const text = (raw || "http://127.0.0.1:8765").trim();
  let u;
  try { u = new URL(text); } catch { throw new Error("API URL is not a valid URL"); }
  if (u.protocol !== "http:" && u.protocol !== "https:") throw new Error("API URL must start with http:// or https://");
  if (u.protocol === "http:" && !LOOPBACK.has(u.hostname)) throw new Error("a remote API URL must use https://");
  if (u.username || u.password) throw new Error("put no credentials in the API URL");
  return u.origin;
}
