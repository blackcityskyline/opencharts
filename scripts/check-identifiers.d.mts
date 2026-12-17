export function scanText(text: string, path: string, allowed?: Set<string>): string[];
export function scanIssue(text: string): string[];
export function stdinReport(text: string): string;
export function scanFixture(name: string): string[];
export function scanTree(root?: string, allowed?: Set<string>): string[];
