/** Time helpers shared by the jobs that triage incoming requests. */

/** Local midnight before `now`, for a daily limit. */
export function localMidnight(now: number): number {
	const d = new Date(now);
	d.setHours(0, 0, 0, 0);
	return d.getTime();
}
