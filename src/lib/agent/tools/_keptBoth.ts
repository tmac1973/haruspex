/**
 * Said after a write the user sent to a new name ("Keep both" in the
 * file-exists dialog). Without it the model, which may have asked to
 * overwrite, read the new name as the tool ignoring it and copied the new
 * file over the old one, undoing the user's choice. No tool registers here,
 * so the notice text can import it.
 */
export function keptBothNote(asked: string, wrote: string): string {
	return (
		`${asked} already existed and the user chose Keep both, so this was written as ` +
		`${wrote}. Leave ${asked} as it is: don't copy or move the new file onto it.`
	);
}
