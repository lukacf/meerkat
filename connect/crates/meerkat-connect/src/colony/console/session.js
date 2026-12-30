// A cookie would also be sent to unrelated applications on other loopback
// ports. Keep the credential in this tab, at this origin, and put it only on
// same-origin fetches (including the Console's fetch-based event streams).
(() => {
  const token = sessionStorage.getItem("meerkat.colony");
  if (!token) return location.replace("/reopen");
  const send = window.fetch.bind(window);
  window.fetch = async (input, init) => {
    const request = new Request(input, init);
    if (new URL(request.url).origin !== location.origin) return send(request);
    request.headers.set("X-Colony-Session", token);
    const response = await send(request, { mode: "same-origin", credentials: "omit", redirect: "error" });
    if (response.status === 401 && response.headers.get("X-Colony-Session") === "expired") {
      sessionStorage.removeItem("meerkat.colony");
      location.replace("/reopen");
    }
    return response;
  };
})();
