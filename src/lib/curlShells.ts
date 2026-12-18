import type { CurlShell } from "./bindings/CurlShell";

/** The shells a curl command can be written for, in the order they're offered. */
export const shells: [CurlShell, string][] = [
  ["bash", "Bash, zsh"],
  ["powerShell", "PowerShell 7.3+"],
  ["windowsPowerShell", "Windows PowerShell 5.1"],
  ["cmd", "Command Prompt (cmd)"],
];

export const shellName = (shell: CurlShell) => shells.find(([s]) => s === shell)?.[1] ?? shell;

/** The shell to offer first: the one the last command was written for, otherwise one that suits
 * this computer. */
export function defaultShell(): CurlShell {
  const saved = localStorage.getItem("curlShell");
  if (shells.some(([s]) => s === saved)) return saved as CurlShell;
  return navigator.userAgent.includes("Windows") ? "powerShell" : "bash";
}

export const rememberShell = (shell: CurlShell) => localStorage.setItem("curlShell", shell);

/** What to type to give the command the secrets it reads from the environment. */
export function setCommand(shell: CurlShell, name: string): string {
  switch (shell) {
    case "bash":
      return `export ${name}='…'`;
    case "cmd":
      return `set ${name}=…`;
    default:
      return `$env:${name} = '…'`;
  }
}
