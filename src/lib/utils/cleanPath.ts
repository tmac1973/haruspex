/** A path with forward slashes and no trailing slash: `C:\a\b\` → `C:/a/b`. */
export function cleanPath(path: string): string {
	return path.replace(/\\/g, '/').replace(/\/+$/, '');
}
