import { endpointHost, installedCall, validNpmSelection, validRegistryNpm } from "./colony-services.mjs";
import { canonicalJson } from "./state.mjs";

const digest = value => typeof value === "string" && /^[a-f0-9]{64}$/.test(value);
const reviewId = value => typeof value === "string" &&
  /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(value);
const text = value => typeof value === "string" && !!value.trim();
const publisherId = value => text(value) && /^[a-z0-9][a-z0-9_.-]{0,127}$/.test(value);
const operationId = value => text(value) && /^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/.test(value);
const bytes = value => new TextEncoder().encode(value).length;
const exact = (value, keys) => value && typeof value === "object" && !Array.isArray(value) &&
  Object.keys(value).length === keys.length && keys.every(key => Object.hasOwn(value, key));

export function archiveHost(value) {
  const host = endpointHost(value);
  if (!host || /^[0-9.]+$|^\[/.test(host)) return "";
  const url = new URL(value);
  return url.href === value && url.port !== "0" ? host : "";
}

function validSchema(value) {
  if (!text(value) || bytes(value) > 16384) return false;
  try {
    return JSON.parse(value)?.type === "object";
  } catch { return false; }
}

export function packageError({ publisher, license, source, operation, archive_url, archive_sha256, pin, input_schema_json }, listing = false) {
  if (!archiveHost(archive_url)) return "Enter a public HTTPS archive URL without credentials, query or fragment.";
  if (!digest(archive_sha256) || !digest(pin)) return "Enter both SHA-256 values as 64 lowercase hexadecimal characters.";
  if (archive_sha256 !== pin) return "The archive digest differs from the independent pin. Verify the release before proceeding.";
  if (!publisherId(publisher)) return "Use a lowercase publisher ID starting with a letter or digit. Dots, underscores and dashes are allowed.";
  if (!text(license) || bytes(license) > 512 || /\p{Cc}/u.test(license)) return "Enter a plain-text license of up to 512 bytes.";
  if (!endpointHost(source)) return "Enter a public HTTPS citation without credentials, query or fragment.";
  if (listing) return;
  if (!operationId(operation)) return "Enter the raw read operation ID, starting with a letter or digit.";
  if (validSchema(input_schema_json)) return;
  return 'Enter the exact public input schema as JSON with "type" set to "object", up to 16 KiB.';
}

function relativeFile(file) {
  return text(file) && !/[\\\p{Cc}]/u.test(file) && !file.split("/").some(part => ["", ".", ".."].includes(part));
}

const softwareKeys = ["publisher", "name", "version", "source", "archive_url", "archive_sha256",
  "entrypoint", "node_sha256", "node_version"];
const reviewKeys = ["review_id", "review_sha256", "software", "tool", "license", "description", "files", "local_mirror"];

function validSoftware(value, listing = false, npm = false) {
  return exact(value, listing ? softwareKeys : [...softwareKeys, "raw_operation", "schema_sha256"]) &&
    publisherId(value.publisher) && text(value.name) && text(value.version) && !!endpointHost(value.source) &&
    (npm ? value.archive_url === null : !!archiveHost(value.archive_url)) && digest(value.archive_sha256) && relativeFile(value.entrypoint) &&
    digest(value.node_sha256) && text(value.node_version) && /^v\d+\.\d+\.\d+$/.test(value.node_version) &&
    (listing || (operationId(value.raw_operation) && digest(value.schema_sha256)));
}

function validReview(result, listing, npm = false) {
  const keys = listing ? [...reviewKeys] : [...reviewKeys, "input_schema_json"];
  if (npm) keys.push("npm");
  if (!listing && result && Object.hasOwn(result, "fields")) keys.push("fields");
  return exact(result, keys) &&
    reviewId(result.review_id) && digest(result.review_sha256) && validSoftware(result.software, listing, npm) &&
    text(result.description) && Array.isArray(result.files) && result.files.every(relativeFile) &&
    result.files.includes(result.software.entrypoint) && new Set(result.files).size === result.files.length &&
    bytes(JSON.stringify(result)) <= (npm ? 3 * 1024 * 1024 : 256 * 1024);
}

function validNpmPackages(npm, files) {
  if (!Array.isArray(npm.packages) || !npm.packages.length || npm.packages.length > 254) return false;
  const paths = new Map();
  for (const row of npm.packages) {
    if (!exact(row, ["path", "package", "version", "sha256", "integrity"]) ||
        !validNpmSelection(row.package, row.version) || !digest(row.sha256) ||
        typeof row.integrity !== "string" || !/^sha512-[A-Za-z0-9+/]{85}[AQgw]==$/.test(row.integrity) ||
        !relativeFile(row.path) || row.path.length > 240 || paths.has(row.path) ||
        !files.has(row.path + "/package.json")) return false;
    const parent = row.path.lastIndexOf("/node_modules/");
    if ((parent < 0 ? row.path : row.path.slice(parent + 1)) !== "node_modules/" + row.package) return false;
    paths.set(row.path, row.version);
  }
  for (const path of paths.keys()) {
    const parent = path.lastIndexOf("/node_modules/");
    if (parent >= 0 && !paths.has(path.slice(0, parent))) return false;
  }
  return paths.get("node_modules/" + npm.package) === npm.version;
}

// This archive is created on the destination. Bind its review to both the
// selected public release and the exact dependency tree shown before launch.
export function checkNpmReview(result, command, lead) {
  const npm = result?.npm, software = result?.software;
  if (!validRegistryNpm(lead) || !validReview(result, true, true) || result.local_mirror !== true ||
      result.tool !== command.tool || !exact(npm, ["package", "version", "server", "description", "license",
        "source", "entrypoint", "archive_sha256", "lock_sha256", "packages"]) ||
      npm.package !== lead.package || npm.version !== lead.package_version ||
      npm.archive_sha256 !== software.archive_sha256 || npm.version !== software.version ||
      !digest(npm.lock_sha256) || npm.server !== "npm-" + npm.lock_sha256.slice(0, 24) ||
      software.name !== npm.server || software.publisher !== "local-npm-import" ||
      npm.entrypoint !== software.entrypoint || !npm.entrypoint.startsWith("node_modules/" + npm.package + "/") ||
      !/\.(js|cjs|mjs)$/.test(npm.entrypoint) || npm.license !== result.license ||
      typeof npm.license !== "string" || !/^[ -~]{1,256}$/.test(npm.license) ||
      npm.description !== result.description || npm.description !== "npm package " + npm.package + "@" + npm.version ||
      npm.source !== software.source || npm.source !== "https://www.npmjs.com/package/" + npm.package + "/v/" + npm.version ||
      !result.files.includes("manifest.json") || !result.files.includes("package-lock.json") ||
      !validNpmPackages(npm, new Set(result.files)))
    throw new Error("The npm review does not match the selected release. Inspect it again.");
  return result;
}

export function checkPackageReview(result, request) {
  const listing = request.action === "preview_package_listing";
  const software = result?.software;
  if (!validReview(result, listing) ||
      result.local_mirror !== Object.hasOwn(request, "mirror_base64") || result.tool !== request.tool ||
      result.license !== request.license || software.publisher !== request.publisher || software.source !== request.source ||
      software.archive_url !== request.archive_url || software.archive_sha256 !== request.archive_sha256 ||
      software.archive_sha256 !== request.pin || (!listing && (result.input_schema_json !== request.input_schema_json ||
        software.raw_operation !== request.operation)))
    throw new Error("The package review is incomplete or differs from the requested release. Inspect the release again.");
  return result;
}

function freshReview(result, previous) {
  return result.review_id !== previous.review_id && result.review_sha256 !== previous.review_sha256;
}

// Mirror Connect's listing limits. Preserve each host-provided schema string
// verbatim so the installation review cannot substitute a different contract.
function validOperations(rows) {
  if (!Array.isArray(rows) || !rows.length || rows.length > 128) return false;
  const names = new Set();
  let total = 0;
  for (const row of rows) {
    if (!exact(row, ["operation", "input_schema_json"]) || !operationId(row.operation) ||
        row.operation.includes(":") || names.has(row.operation) || !validSchema(row.input_schema_json)) return false;
    names.add(row.operation);
    total += bytes(row.input_schema_json);
  }
  return total <= 128 * 1024;
}

export function checkPackageTools(result, preview) {
  if (!exact(result, ["review_id", "review_sha256", "tool", "operations"]) ||
      !reviewId(result.review_id) || !digest(result.review_sha256) || !freshReview(result, preview) ||
      result.tool !== preview.tool || !validOperations(result.operations) || bytes(JSON.stringify(result)) > 256 * 1024)
    throw new Error("The package tool list is incomplete or does not match this review. Inspect the release again.");
  return result;
}

// A selection consumes the list and creates a separate installation review.
// Bind it to the original preview without retaining the uploaded archive.
export function checkSelectedPackage(result, preview, tools, operation) {
  const selected = tools.operations.find(row => row.operation === operation);
  if (!selected || !validReview(result, false, !!preview.npm) || !freshReview(result, preview) || !freshReview(result, tools) ||
      (preview.npm && canonicalJson(result.npm) !== canonicalJson(preview.npm)) ||
      result.tool !== preview.tool || result.software.raw_operation !== operation ||
      result.input_schema_json !== selected.input_schema_json ||
      !softwareKeys.every(key => result.software[key] === preview.software[key]) ||
      result.local_mirror !== preview.local_mirror || result.license !== preview.license ||
      result.description !== preview.description || canonicalJson(result.files) !== canonicalJson(preview.files))
    throw new Error("The installation review differs from the inspected software or selected operation. Inspect the release again.");
  return result;
}

export function validInstallation(item, tool, allowNpm = false) {
  return exact(item, ["tool", "receipt_sha256", "software"]) && item.tool === tool &&
    validSoftware(item.software, false, allowNpm && item.software?.archive_url === null) &&
    installedCall({ receipt_sha256: item.receipt_sha256, raw_operation: item.software.raw_operation });
}

export function checkInstallation(item, review) {
  if (!validInstallation(item, review.tool, !!review.npm) || canonicalJson(item.software) !== canonicalJson(review.software))
    throw new Error("The host did not confirm the reviewed installation. Check the package again before selecting a source.");
  return item;
}
