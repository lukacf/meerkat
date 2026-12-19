import { endpointHost, installedCall } from "./colony-services.mjs";
import { canonicalJson } from "./state.mjs";

const digest = value => typeof value === "string" && /^[a-f0-9]{64}$/.test(value);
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

export function packageError({ publisher, license, source, operation, archive_url, archive_sha256, pin, input_schema_json }) {
  if (!archiveHost(archive_url)) return "Enter a public HTTPS archive URL without credentials, query or fragment.";
  if (!digest(archive_sha256) || !digest(pin)) return "Enter both SHA-256 values as 64 lowercase hexadecimal characters.";
  if (archive_sha256 !== pin) return "The archive digest differs from the independent pin. Verify the release before proceeding.";
  if (!publisherId(publisher)) return "Use a lowercase publisher ID starting with a letter or digit. Dots, underscores and dashes are allowed.";
  if (!text(license) || bytes(license) > 512 || /\p{Cc}/u.test(license)) return "Enter a plain-text license of up to 512 bytes.";
  if (!endpointHost(source)) return "Enter a public HTTPS citation without credentials, query or fragment.";
  if (!operationId(operation)) return "Enter the raw read operation ID, starting with a letter or digit.";
  if (text(input_schema_json) && bytes(input_schema_json) <= 16384) {
    try {
      if (JSON.parse(input_schema_json)?.type === "object") return;
    } catch { /* The destination also rejects duplicate keys and checks the full schema. */ }
  }
  return 'Enter the exact public input schema as JSON with "type" set to "object", up to 16 KiB.';
}

function relativeFile(file) {
  return text(file) && !/[\\\p{Cc}]/u.test(file) && !file.split("/").some(part => ["", ".", ".."].includes(part));
}

function validSoftware(value) {
  return exact(value, ["publisher", "name", "version", "source", "archive_url", "archive_sha256", "entrypoint",
    "node_sha256", "node_version", "raw_operation", "schema_sha256"]) &&
    publisherId(value.publisher) && text(value.name) && text(value.version) && !!endpointHost(value.source) &&
    !!archiveHost(value.archive_url) && digest(value.archive_sha256) && relativeFile(value.entrypoint) &&
    digest(value.node_sha256) && text(value.node_version) && /^v\d+\.\d+\.\d+$/.test(value.node_version) &&
    operationId(value.raw_operation) && digest(value.schema_sha256);
}

export function checkPackageReview(result, request) {
  const software = result?.software;
  if (!exact(result, ["review_id", "review_sha256", "software", "tool", "input_schema_json", "license", "description", "files", "local_mirror"]) ||
      !text(result.review_id) || !digest(result.review_sha256) || !validSoftware(software) ||
      result.local_mirror !== Object.hasOwn(request, "mirror_base64") || result.tool !== request.tool ||
      result.input_schema_json !== request.input_schema_json || result.license !== request.license ||
      software.publisher !== request.publisher || software.source !== request.source || software.raw_operation !== request.operation ||
      software.archive_url !== request.archive_url || software.archive_sha256 !== request.archive_sha256 ||
      software.archive_sha256 !== request.pin || !text(result.description) ||
      !Array.isArray(result.files) || !result.files.every(relativeFile) || !result.files.includes(software.entrypoint))
    throw new Error("The package review is incomplete or differs from the requested release. Inspect the release again.");
  return result;
}

export function validInstallation(item, tool) {
  return exact(item, ["tool", "receipt_sha256", "software"]) && item.tool === tool && validSoftware(item.software) &&
    installedCall({ receipt_sha256: item.receipt_sha256, raw_operation: item.software.raw_operation });
}

export function checkInstallation(item, review) {
  if (!validInstallation(item, review.tool) || canonicalJson(item.software) !== canonicalJson(review.software))
    throw new Error("The host did not confirm the reviewed installation. Check the package again before selecting a source.");
  return item;
}
