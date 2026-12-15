// Pictures from the Rust side arrive as base64 `data:` URLs. Used as they are, each one stays in the
// web view as a long string plus the decoded picture, and paging through hundreds of photos (a whole
// scan, four to eight corners and the stamp for every photo) piled them up until the app crawled.
// As `blob:` URLs they are released the moment the next photo replaces them.

/** A `blob:` URL for a `data:` URL (anything else is returned unchanged). Release it with `revokeUrl`. */
export function toBlobUrl(dataUrl: string): string {
  const comma = dataUrl.indexOf(",");
  if (!dataUrl.startsWith("data:") || comma < 0) return dataUrl;
  const meta = dataUrl.slice(5, comma);
  if (!meta.endsWith(";base64")) return dataUrl;
  try {
    const bin = atob(dataUrl.slice(comma + 1));
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    const type = meta.slice(0, -";base64".length) || "application/octet-stream";
    return URL.createObjectURL(new Blob([bytes], { type }));
  } catch {
    return dataUrl; // not valid base64: show it the old way rather than not at all
  }
}

export function revokeUrl(url: string | null | undefined) {
  if (url && url.startsWith("blob:")) URL.revokeObjectURL(url);
}
