import assert from "node:assert/strict";
import test from "node:test";
import {
  DEFAULT_SHORTCUTS,
  effectiveBinding,
  findShortcutConflict,
  formatBindingToKbd,
  hasAnyCustomShortcut,
  isShortcutCustomized,
  keyEventToBinding,
  normalizeBinding,
  parseStoredOverrides,
} from "../ui/shortcutLogic.ts";

test("normalizeBinding canonicalizes modifiers and keys", () => {
  assert.equal(normalizeBinding("Shift+Cmd+F"), "mod+shift+f");
  assert.equal(normalizeBinding("CTRL+`"), "ctrl+`");
  assert.equal(normalizeBinding("Option+M"), "alt+m");
  assert.equal(normalizeBinding("mod+="), "mod+plus");
  assert.equal(normalizeBinding("mod+-"), "mod+minus");
  assert.equal(normalizeBinding("F5"), "f5");
  assert.equal(normalizeBinding("invalid+key+extra"), null);
  assert.equal(normalizeBinding(""), null);
});

test("formatBindingToKbd follows Apple HIG modifier order on macOS and Ctrl+Shift elsewhere", () => {
  assert.equal(formatBindingToKbd("mod+k", "macos"), "⌘ K");
  assert.equal(formatBindingToKbd("mod+shift+f", "macos"), "⇧ ⌘ F");
  assert.equal(formatBindingToKbd("ctrl+`", "macos"), "⌃ `");
  assert.equal(formatBindingToKbd("alt+m", "macos"), "⌥ M");
  assert.equal(formatBindingToKbd("mod+shift+f", "macos", true), "⇧⌘F");
  assert.equal(formatBindingToKbd("mod+shift+f", "other"), "Ctrl+Shift+F");
});

test("keyEventToBinding handles physical code on Option combos, rejects reserved/unmodified keys, and supports Escape/Backspace", () => {
  // macOS Option+M produces `key: "µ"`, `code: "KeyM"` — physical code wins!
  assert.deepEqual(
    keyEventToBinding(
      { key: "µ", code: "KeyM", modifiers: { control: false, alt: true, shift: false, platform: false } },
      true,
    ),
    { kind: "binding", binding: "alt+m" },
  );

  // Command+Plus / Command+Minus / Command+0 (including Numpad)
  assert.deepEqual(
    keyEventToBinding(
      { key: "=", code: "Equal", modifiers: { control: false, alt: false, shift: false, platform: true } },
      true,
    ),
    { kind: "binding", binding: "mod+plus" },
  );
  assert.deepEqual(
    keyEventToBinding(
      { key: "+", code: "NumpadAdd", modifiers: { control: false, alt: false, shift: false, platform: true } },
      true,
    ),
    { kind: "binding", binding: "mod+plus" },
  );
  assert.deepEqual(
    keyEventToBinding(
      { key: "-", code: "NumpadSubtract", modifiers: { control: false, alt: false, shift: false, platform: true } },
      true,
    ),
    { kind: "binding", binding: "mod+minus" },
  );
  assert.deepEqual(
    keyEventToBinding(
      { key: "0", code: "Numpad0", modifiers: { control: false, alt: false, shift: false, platform: true } },
      true,
    ),
    { kind: "binding", binding: "mod+0" },
  );

  // Command+J
  assert.deepEqual(
    keyEventToBinding(
      { key: "j", code: "KeyJ", modifiers: { control: false, alt: false, shift: false, platform: true } },
      true,
    ),
    { kind: "binding", binding: "mod+j" },
  );

  // Synthetic event with empty code falls back to logical key
  assert.deepEqual(
    keyEventToBinding(
      { key: "K", code: "", modifiers: { control: false, alt: false, shift: true, platform: true } },
      true,
    ),
    { kind: "binding", binding: "mod+shift+k" },
  );

  // Escape cancels, Backspace clears, bare modifier is ignored
  assert.deepEqual(
    keyEventToBinding(
      { key: "Escape", code: "Escape", modifiers: { control: false, alt: false, shift: false, platform: false } },
      true,
    ),
    { kind: "cancel" },
  );
  assert.deepEqual(
    keyEventToBinding(
      { key: "Backspace", code: "Backspace", modifiers: { control: false, alt: false, shift: false, platform: false } },
      true,
    ),
    { kind: "clear" },
  );
  assert.deepEqual(
    keyEventToBinding(
      { key: "Meta", code: "MetaLeft", modifiers: { control: false, alt: false, shift: false, platform: true } },
      true,
    ),
    { kind: "ignore" },
  );

  // Bare letter rejected (would break typing)
  assert.deepEqual(
    keyEventToBinding(
      { key: "k", code: "KeyK", modifiers: { control: false, alt: false, shift: false, platform: false } },
      true,
    ),
    { kind: "invalid", reason: "need_modifier" },
  );

  // Reserved system/edit shortcuts rejected
  const cmdQ = keyEventToBinding(
    { key: "q", code: "KeyQ", modifiers: { control: false, alt: false, shift: false, platform: true } },
    true,
  );
  assert.equal(cmdQ.kind, "invalid");
  if (cmdQ.kind === "invalid") assert.equal(cmdQ.reason, "reserved");

  const cmdC = keyEventToBinding(
    { key: "c", code: "KeyC", modifiers: { control: false, alt: false, shift: false, platform: true } },
    true,
  );
  assert.equal(cmdC.kind, "invalid");
  if (cmdC.kind === "invalid") assert.equal(cmdC.reason, "reserved");

  // Function key allowed standalone
  assert.deepEqual(
    keyEventToBinding(
      { key: "F6", code: "F6", modifiers: { control: false, alt: false, shift: false, platform: false } },
      true,
    ),
    { kind: "binding", binding: "f6" },
  );
});

test("conflict detection, overrides, and storage sanitization work accurately", () => {
  const defaults = {};
  assert.equal(effectiveBinding("command_palette", defaults), "mod+k");
  assert.equal(findShortcutConflict("inbox", "mod+k", defaults)?.id, "command_palette");
  assert.equal(findShortcutConflict("command_palette", "mod+k", defaults), null);
  assert.equal(hasAnyCustomShortcut(defaults), false);

  const overrides = { command_palette: "mod+j", inbox: "" };
  assert.equal(effectiveBinding("command_palette", overrides), "mod+j");
  assert.equal(effectiveBinding("inbox", overrides), "");
  assert.equal(isShortcutCustomized("command_palette", overrides), true);
  assert.equal(isShortcutCustomized("new_chat", overrides), false);
  assert.equal(hasAnyCustomShortcut(overrides), true);
  // Once inbox is unbound, mod+i is free for another command!
  assert.equal(findShortcutConflict("command_palette", "mod+i", overrides), null);

  // parseStoredOverrides drops unknown IDs, reserved bindings, and malformed values
  const sanitized = parseStoredOverrides(
    JSON.stringify({
      command_palette: "Cmd+J",
      inbox: "",
      settings: "mod+q",
      steer_run: "mod+x",
      nonexistent: "mod+9",
    }),
  );
  assert.deepEqual(sanitized, { command_palette: "mod+j", inbox: "" });
  assert.equal(DEFAULT_SHORTCUTS.filter((s) => s.configurable).length, 18);
  assert.equal(effectiveBinding("zoom_in", defaults), "mod+plus");
  assert.equal(effectiveBinding("zoom_out", defaults), "mod+minus");
  assert.equal(effectiveBinding("zoom_reset", defaults), "mod+0");
});
