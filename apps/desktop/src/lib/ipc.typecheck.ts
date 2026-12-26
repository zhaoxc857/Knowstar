// Compile-only contract tests. If a call becomes too permissive, tsc reports
// the unused @ts-expect-error on that line. Never send these calls to Tauri.
import { invokeCommand } from "./ipc";

export function checkCommandArguments() {
  invokeCommand("app_info");
  invokeCommand("course_create", { title: "Math" });
  invokeCommand("course_create", { title: "Math", description: null });
  invokeCommand("course_list");
  invokeCommand("material_read_slide_image", { materialId: "m", page: 1 });
  // @ts-expect-error Commands with no arguments must not take a payload.
  invokeCommand("app_info", { id: "x" });
  // @ts-expect-error This command requires a payload.
  invokeCommand("course_create");
  // @ts-expect-error A required argument may not be omitted.
  invokeCommand("course_create", { description: "Math" });
  // @ts-expect-error Unrecognized properties must not disappear silently.
  invokeCommand("course_create", { title: "Math", descripton: "typo" });
  // @ts-expect-error The Rust String is non-nullable.
  invokeCommand("course_create", { title: null });
  // @ts-expect-error The optional description must still be a string or null.
  invokeCommand("course_create", { title: "Math", description: false });
  // @ts-expect-error The wire name uses camelCase.
  invokeCommand("material_read_slide_image", { material_id: "m", page: 1 });
  // @ts-expect-error A numeric argument cannot be passed as a string.
  invokeCommand("material_read_slide_image", { materialId: "m", page: "1" });
  // @ts-expect-error Vector element types must match too.
  invokeCommand("material_scan_paths", { paths: [1] });
  // @ts-expect-error The event channel is a required input.
  invokeCommand("export_download_tools", { force: false });
  // @ts-expect-error The nested settings object is missing required fields.
  invokeCommand("settings_set", { settings: { uiLang: "en-US" } });
}
