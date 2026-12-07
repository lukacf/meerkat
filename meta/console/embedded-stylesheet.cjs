// The browser artifact keeps its inline fonts. Store each distinct font URL
// once in the Rust source package; concat! restores the original bytes at
// compile time, with no font requests or runtime decoding.
function rustString(text) {
  return `"${text.replace(/["\\\x00-\x1f\x7f]/g, (char) => {
    if (char === '"' || char === "\\") return `\\${char}`;
    return `\\x${char.charCodeAt(0).toString(16).padStart(2, "0")}`;
  })}"`;
}

function embeddedStylesheet(css) {
  const fonts = new Map();
  const parts = [];
  let end = 0;
  for (const match of css.matchAll(/data:font\/woff2;base64,[A-Za-z0-9+/]+={0,2}/g)) {
    const url = match[0];
    if (!fonts.has(url)) fonts.set(url, fonts.size);
    parts.push(rustString(css.slice(end, match.index)), `font!(${fonts.get(url)})`);
    end = match.index + url.length;
  }
  parts.push(rustString(css.slice(end)));
  if (!fonts.size) return `${parts[0]}\n`;
  const arms = Array.from(fonts, ([url, id]) => `        (${id}) => { ${rustString(url)} };`);
  return ["{", "    macro_rules! font {", ...arms, "    }", "    concat!(",
    ...parts.map((part) => `        ${part},`), "    )", "}", ""].join("\n");
}

module.exports = { embeddedStylesheet };
