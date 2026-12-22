/** Seconds rounded to a tenth, as the music tools and requests give them. */
export function roundTenth(seconds: number): number {
	return Math.round(seconds * 10) / 10;
}
