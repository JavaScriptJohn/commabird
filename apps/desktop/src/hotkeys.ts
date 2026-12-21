// What a hotkey would clash with: the system's own shortcuts, keys you type
// with, and the apps people commonly have that grab the same keys (ChatGPT,
// Raycast and Alfred all open with ⌥Space on a Mac). Apps are named only when
// they're on this computer (see apps.rs), so the warning is about this
// machine, not a list of everything that could go wrong.

import { hotkeyParts, isLinux, isMac, isTypingKey, OS } from './api';

export type AdviceLevel = 'good' | 'note' | 'warn' | 'stop';

export interface Advice {
  level: AdviceLevel;
  text: string;
  /** A better key to offer in one click. */
  suggest?: string;
}

/** What the computer told us: app names (lowercased), and whether the keyboard is US-like. */
export interface Machine {
  apps: string[];
  usKeyboard: boolean | null;
}

const MODS = ['Ctrl', 'Alt', 'Shift', 'Super'];

/** "Super+Alt+Space" -> "Alt+Super+Space", so tables can list one spelling. */
export function normalize(accel: string): string {
  const parts = accel.split('+');
  if (parts.length === 1) return accel;
  const key = parts[parts.length - 1];
  return [...MODS.filter((m) => parts.includes(m)), key].join('+');
}

/** "⌥ Option + Space" style, for sentences. */
export function spoken(accel: string): string {
  if (!isMac) return hotkeyParts(accel).join('+');
  const short: Record<string, string> = { '⌥ Option': '⌥', '⌃ Control': '⌃', Shift: '⇧' };
  return hotkeyParts(accel)
    .map((p) => short[p] ?? p)
    .join('');
}

/** The default key on each system, and a second choice when that's the one in trouble. */
export const BEST = 'Ctrl+Alt+KeyJ';
const NEXT = isMac ? 'RightAlt' : 'CapsLock';

// ---- apps that take keys --------------------------------------------------------

interface AppClash {
  name: string;
  /** Matches the names apps.rs reports (exe or bundle names, lowercased). */
  match: RegExp;
  keys: string[];
  /** What happens when both react. */
  does?: string;
}

const MAC_APPS: AppClash[] = [
  { name: 'ChatGPT', match: /^chatgpt$/, keys: ['Alt+Space'] },
  { name: 'Raycast', match: /^raycast$/, keys: ['Alt+Space'] },
  { name: 'Alfred', match: /^alfred( \d)?$/, keys: ['Alt+Space'] },
  { name: 'Wispr Flow', match: /^wispr ?flow$/, keys: ['Fn'] },
  { name: 'VirtualBox', match: /^virtualbox(vm)?$/, keys: ['LeftWin'], does: 'it’s VirtualBox’s host key' },
  { name: 'Claude', match: /^claude$/, keys: ['CapsLock'], does: 'it’s Claude’s voice key when dictation is on there' },
];

const WIN_APPS: AppClash[] = [
  { name: 'ChatGPT', match: /^chatgpt$/, keys: ['Alt+Space'] },
  { name: 'Copilot', match: /copilot/, keys: ['Alt+Space'] },
  { name: 'Gemini', match: /^gemini$/, keys: ['Alt+Space'] },
  { name: 'PowerToys Run', match: /^powertoys\.powerlauncher$/, keys: ['Alt+Space'] },
  { name: 'Command Palette', match: /^microsoft\.cmdpal/, keys: ['Alt+Super+Space'] },
  { name: 'VirtualBox', match: /^virtualbox(vm)?$/, keys: ['RightCtrl'], does: 'it’s VirtualBox’s host key' },
  { name: 'the NVIDIA overlay', match: /^nvidia (overlay|share|app)$/, keys: ['Alt+KeyZ'] },
];

// Linux: VirtualBox's host key is Right Ctrl there too.
const LINUX_APPS: AppClash[] = [{ name: 'VirtualBox', match: /^virtualbox(vm)?$/, keys: ['RightCtrl'], does: 'it’s VirtualBox’s host key' }];

function appsUsing(accel: string, apps: string[]): AppClash[] {
  const key = normalize(accel);
  return (isMac ? MAC_APPS : isLinux ? LINUX_APPS : WIN_APPS).filter((a) => a.keys.includes(key) && apps.some((n) => a.match.test(n)));
}

function names(list: string[]): string {
  return list.length < 2 ? list.join('') : `${list.slice(0, -1).join(', ')} and ${list[list.length - 1]}`;
}

// ---- the system's own shortcuts ---------------------------------------------------

type Rule = [level: AdviceLevel, text: string];

const MAC_SYSTEM: Record<string, Rule> = {
  'Super+Space': ['stop', '⌘Space opens Spotlight.'],
  'Ctrl+Super+Space': ['stop', '⌃⌘Space opens the emoji picker.'],
  'Alt+Super+Space': ['warn', '⌥⌘Space opens a Finder search window.'],
  'Ctrl+Space': ['note', 'macOS uses ⌃Space to switch keyboard languages when you have more than one.'],
  'Ctrl+Alt+Space': ['note', 'macOS uses ⌃⌥Space to switch keyboard languages when you have more than one.'],
  'Super+Tab': ['stop', '⌘Tab switches apps.'],
  'Super+Backquote': ['warn', '⌘` switches between an app’s windows.'],
  'Shift+Super+Digit3': ['stop', '⇧⌘3 takes a screenshot.'],
  'Shift+Super+Digit4': ['stop', '⇧⌘4 takes a screenshot.'],
  'Shift+Super+Digit5': ['stop', '⇧⌘5 opens the screenshot tools.'],
  'Ctrl+Super+KeyQ': ['stop', '⌃⌘Q locks your Mac.'],
  'Ctrl+Super+KeyF': ['warn', '⌃⌘F makes windows full screen.'],
};

const WIN_SYSTEM: Record<string, Rule> = {
  'Alt+Space': ['warn', 'Alt+Space opens the window menu in Windows apps.'],
  'Alt+Tab': ['stop', 'Alt+Tab switches windows.'],
  'Alt+F4': ['stop', 'Alt+F4 closes windows.'],
  'Alt+Escape': ['stop', 'Windows uses Alt+Esc to switch windows.'],
  'Ctrl+Escape': ['stop', 'Ctrl+Esc opens Start.'],
  'Ctrl+Shift+Escape': ['stop', 'Ctrl+Shift+Esc opens Task Manager.'],
  'Ctrl+Alt+Delete': ['stop', 'Windows keeps Ctrl+Alt+Del for itself.'],
  'Ctrl+Space': ['note', 'Ctrl+Space switches typing modes on Chinese, Japanese and Korean keyboards, and code editors use it for suggestions.'],
  'Shift+Space': ['warn', 'You’d lose Space while holding Shift, which is easy to do mid-sentence.'],
  'Shift+Tab': ['stop', 'Shift+Tab moves back between fields.'],
  'Super+Space': ['warn', 'Win+Space switches keyboard languages.'],
  'Super+KeyH': ['warn', 'Win+H starts Windows voice typing.'],
  'Super+KeyL': ['stop', 'Win+L locks your PC.'],
  'Super+KeyD': ['stop', 'Win+D shows the desktop.'],
  'Super+KeyE': ['stop', 'Win+E opens File Explorer.'],
  'Super+KeyR': ['stop', 'Win+R opens Run.'],
  'Super+KeyV': ['stop', 'Win+V opens clipboard history.'],
  'Super+KeyG': ['warn', 'Win+G opens the Game Bar.'],
  'Super+Tab': ['stop', 'Win+Tab opens Task View.'],
  'Super+Period': ['warn', 'Win+. opens the emoji picker.'],
  'Shift+Super+KeyS': ['stop', 'Win+Shift+S takes a screenshot.'],
};

// Xfce's own keys (Xubuntu); GNOME and KDE share most of them.
const LINUX_SYSTEM: Record<string, Rule> = {
  'Alt+Space': ['warn', 'Alt+Space opens the window menu.'],
  'Alt+Tab': ['stop', 'Alt+Tab switches windows.'],
  'Alt+F4': ['stop', 'Alt+F4 closes windows.'],
  'Alt+F2': ['warn', 'Alt+F2 opens the app finder.'],
  'Alt+F3': ['warn', 'Alt+F3 opens the app finder.'],
  'Ctrl+Escape': ['warn', 'Ctrl+Esc opens the apps menu.'],
  'Ctrl+Alt+Delete': ['stop', 'Ctrl+Alt+Del locks the screen or logs out.'],
  'Ctrl+Alt+KeyT': ['stop', 'Ctrl+Alt+T opens a terminal.'],
  'Ctrl+Alt+KeyL': ['stop', 'Ctrl+Alt+L locks the screen.'],
  'Ctrl+Alt+KeyD': ['warn', 'Ctrl+Alt+D shows the desktop.'],
  'Ctrl+Space': ['note', 'Ctrl+Space switches typing modes on Chinese, Japanese and Korean keyboards, and code editors use it for suggestions.'],
  'Shift+Space': ['warn', 'You’d lose Space while holding Shift, which is easy to do mid-sentence.'],
  'Shift+Tab': ['stop', 'Shift+Tab moves back between fields.'],
  'Super+Space': ['warn', 'Super+Space switches keyboard languages on many desktops.'],
};

// Shortcuts nearly every app has: Copy, Paste and friends.
const EDIT_KEYS: Record<string, string> = {
  KeyC: 'Copy',
  KeyV: 'Paste',
  KeyX: 'Cut',
  KeyZ: 'Undo',
  KeyY: 'Redo',
  KeyA: 'Select all',
  KeyS: 'Save',
  KeyF: 'Find',
  KeyP: 'Print',
  KeyN: 'New',
  KeyT: 'New tab',
  KeyW: 'Close',
  KeyQ: 'Quit',
  KeyO: 'Open',
  KeyR: 'Reload',
  KeyH: 'Hide',
  KeyM: 'Minimize',
  KeyB: 'Bold',
  KeyI: 'Italic',
  KeyU: 'Underline',
  KeyL: 'the address bar',
  KeyK: 'Insert link',
  Comma: 'Settings',
};
const MUST_KEEP = new Set(['KeyC', 'KeyV', 'KeyX', 'KeyZ', 'KeyA', 'KeyS', 'KeyQ', 'KeyW']);

// F-keys CommaBird takes over completely (single keys other than modifiers are swallowed).
const F_KEYS: Record<string, string> = {
  F1: 'opens help',
  F2: 'renames files',
  F3: 'searches',
  F4: 'opens the address bar',
  F5: 'refreshes pages',
  F6: 'jumps to the address bar',
  F7: 'checks spelling in Word',
  F10: 'opens menus',
  F11: 'goes full screen',
  F12: 'opens developer tools and Save As',
};

// ---- the verdict ------------------------------------------------------------------

const RANK: Record<AdviceLevel, number> = { good: 0, note: 1, warn: 2, stop: 3 };

/** How the hotkey would get along with this computer. Null while there's nothing to say. */
export function adviseHotkey(accel: string, machine: Machine): Advice | null {
  if (!accel) return null;
  const key = normalize(accel);
  // The key to offer instead: the usual one, unless that's this one or another app here has it.
  const better = () => [BEST, NEXT].find((k) => k !== key && !appsUsing(k, machine.apps).length) ?? NEXT;
  const BEST_HERE = better();
  const parts = key.split('+');
  const last = parts[parts.length - 1];
  const mods = parts.slice(0, -1);
  const found: Advice[] = [];
  const add = (level: AdviceLevel, text: string, suggest?: string) => found.push({ level, text, suggest });

  // Other apps on this computer that grab the same key.
  const apps = appsUsing(key, machine.apps);
  if (apps.length) {
    const own = apps.filter((a) => a.does);
    const both = apps.filter((a) => !a.does);
    if (both.length)
      add(
        'warn',
        `${names(both.map((a) => a.name))} ${both.length > 1 ? 'are' : 'is'} on this ${OS.machine} and ${both.length > 1 ? 'open' : 'opens'} with ${spoken(key)} too, so both would pop up.`,
        BEST_HERE,
      );
    for (const a of own) add('warn', `${a.name} is on this ${OS.machine}, and ${a.does}.`, BEST_HERE);
  }

  // The system's own shortcuts.
  const sys = (isMac ? MAC_SYSTEM : isLinux ? LINUX_SYSTEM : WIN_SYSTEM)[key];
  if (sys) add(sys[0], sys[1], RANK[sys[0]] >= RANK.warn ? BEST_HERE : undefined);

  if (mods.length) {
    const main = isMac ? 'Super' : 'Ctrl';
    // ⌘ + a letter (Mac) or Ctrl + a letter (Windows): an app shortcut.
    if (mods.length === 1 && mods[0] === main && !sys) {
      const what = EDIT_KEYS[last];
      if (what && MUST_KEEP.has(last)) add('stop', `${spoken(key)} is ${what} in nearly every app.`, BEST_HERE);
      else if (what) add('warn', `Most apps use ${spoken(key)} for ${what}.`, BEST_HERE);
      else if (/^(Key[A-Z]|Digit\d)$/.test(last)) add('warn', `Apps use ${isMac ? '⌘' : 'Ctrl'} plus a letter for their own shortcuts, so ${spoken(key)} may already do something.`, BEST_HERE);
    }
    // Shift + a typing key types a capital or a symbol.
    if (mods.every((m) => m === 'Shift') && isTypingKey(last)) add('stop', `${spoken(key)} types a character, so you couldn’t type it anymore.`, BEST_HERE);
    // Option + a letter types accents and symbols on a Mac.
    if (isMac && mods.length === 1 && mods[0] === 'Alt' && /^(Key[A-Z]|Digit\d)$/.test(last))
      add('warn', `${spoken(key)} types a special character (like é or ©) on a Mac.`, BEST_HERE);
    // Alt + a letter opens menus on Windows.
    if (!isMac && mods.length === 1 && mods[0] === 'Alt' && /^Key[A-Z]$/.test(last) && !sys)
      add('note', `In many apps ${spoken(key)} opens a menu (Alt+F opens File).`);
    // Win + a letter: Windows has most of them.
    if (!isMac && mods.length === 1 && mods[0] === 'Super' && !sys && /^(Key[A-Z]|Digit\d)$/.test(last))
      add('warn', isLinux ? 'Your desktop uses Super plus many letters for its own shortcuts.' : `Windows uses Win plus most letters and numbers for its own shortcuts.`, BEST_HERE);
  } else {
    // A single key.
    if (isTypingKey(key)) add('stop', `${hotkeyParts(key)[0]} would stop typing while CommaBird runs.`, BEST_HERE);
    else if (/^Numpad\d$/.test(key)) add('warn', 'This number pad key would stop typing while CommaBird runs.', BEST_HERE);
    else if (/^(Arrow(Left|Right|Up|Down)|Home|End|PageUp|PageDown|Delete)$/.test(key))
      add('stop', `You use ${hotkeyParts(key)[0]} to move around text, and it would stop working.`, BEST_HERE);
    else if (!isMac && F_KEYS[key]) add('note', `CommaBird takes ${key} over, so apps won’t see it (it usually ${F_KEYS[key]}).`);
    else if (!isMac && key === 'PrintScreen') add('warn', 'Print Screen wouldn’t take screenshots anymore.', BEST_HERE);
    else if (!isMac && key === 'CapsLock') add('note', 'Caps Lock won’t switch capitals on while it’s your hotkey. Shift still works.');
    else if (!isMac && key === 'ContextMenu') add('note', 'The Menu key won’t open right-click menus while it’s your hotkey.');
    else if (isLinux && key === 'LeftWin') add('warn', 'Left Super opens the apps menu, so it would pop up every time you dictate.', BEST_HERE);
    else if (isLinux && key === 'RightWin') add('note', 'Fine on most keyboards. If Right Super opens your apps menu, pick another key.');
    else if (!isMac && (key === 'LeftWin' || key === 'RightWin')) add('note', 'Tapping Win won’t open Start while it’s your hotkey. Win shortcuts still work.');
    else if (!isMac && key === 'RightAlt') {
      if (machine.usKeyboard === false)
        add('warn', 'Your keyboard uses this key as AltGr to type characters like @ and €, so CommaBird would start every time you do.', BEST_HERE);
      else if (machine.usKeyboard === null) add('note', 'If your keyboard has AltGr here (for @, € or é), pick another key.');
    } else if (isMac && key === 'Fn')
      add('note', 'If 🌐 Fn also opens emoji or switches language, set “Press 🌐 key to” to Do Nothing in System Settings › Keyboard.');
    else if (isMac && key === 'CapsLock')
      add('note', 'On a Mac, Caps Lock can’t be held down, so it works as tap to start and tap again to stop.');
    else if (isMac && key === 'LeftWin') add('note', 'Fine, but you press Left ⌘ for shortcuts all day. Right ⌘ is easier to keep apart.', 'RightWin');
    else if (!isMac && key === 'LeftCtrl') add('note', 'Fine, but you press Left Ctrl for shortcuts all day. Right Ctrl is easier to keep apart.', 'RightCtrl');
    else if (key === 'LeftShift' || key === 'RightShift')
      add('warn', 'You hold Shift for every capital letter, so CommaBird would keep starting and stopping.', BEST_HERE);
    else if (isMac && key === 'Dictation') add('stop', 'The preview leaves Apple Dictation unchanged. Pick another shortcut.', BEST_HERE);
  }

  if (!found.length) {
    const single = !mods.length;
    return {
      level: 'good',
      text: single
        ? `Good pick. ${hotkeyParts(key)[0]} does nothing on its own, so it’s all yours.`
        : `Good pick. Nothing on this ${OS.machine} that we know of uses ${spoken(key)}.`,
    };
  }
  // The most serious one wins; app clashes come first among equals.
  return found.reduce((a, b) => (RANK[b.level] > RANK[a.level] ? b : a));
}

/** For quick-pick buttons: only the problems worth a mark. */
export function pickWarning(accel: string, machine: Machine): Advice | null {
  const a = adviseHotkey(accel, machine);
  return a && RANK[a.level] >= RANK.warn ? a : null;
}
