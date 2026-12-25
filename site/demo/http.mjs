// Upstream helpers shared by the NOAA feed and archive REST adapters.

/**
 * Reads a JSON response within a byte budget, rejecting oversized bodies
 * before parsing them into memory. Streams the body when one is available so
 * the limit holds even without a trustworthy Content-Length header.
 */
export async function readJsonWithin(response, maxBytes, message) {
  const declared = Number(response.headers?.get?.('content-length') ?? '');
  if (Number.isFinite(declared) && declared > maxBytes) {
    await response.body?.cancel?.();
    throw new Error(message);
  }
  const reader = response.body?.getReader?.();
  if (!reader) {
    // Plain-object response stand-ins (as in tests) have no stream to bound.
    return response.json();
  }
  const decoder = new TextDecoder();
  let text = '';
  let bytes = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return JSON.parse(text + decoder.decode());
    bytes += value.byteLength;
    if (bytes > maxBytes) {
      await reader.cancel().catch(() => {});
      throw new Error(message);
    }
    text += decoder.decode(value, { stream: true });
  }
}
