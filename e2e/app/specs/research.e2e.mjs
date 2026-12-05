import { FAKE_LLM, REMOTE, seed, useScenario, byText } from '../helpers.mjs';

/**
 * A research job runs in haruspex-core: Run now hands it to the core, which
 * runs each step against the model and writes the run to the database, and
 * the Jobs tab shows it from there.
 */
describe('a research job', () => {
	it('runs its steps in order, each given the one before', async () => {
		await useScenario('research-job');
		await seed(REMOTE);

		await (await $('button=Jobs')).click();
		await (await $('button=+ New')).click();
		await (await $('input[placeholder="Morning headlines"]')).setValue('Weather digest');
		// One editor section is open at a time; a new job opens at Basics.
		await (await byText('Steps')).click();
		await (
			await $('textarea[placeholder="What should this step do?"]')
		).setValue('Find the weather in Lisbon.');
		await (await $('button=+ Add step')).click();
		await (
			await $('textarea[placeholder^="Will receive the previous step"]')
		).setValue('Summarise it in one line.');
		await (await $('button=Save')).click();
		await (await $('button[title^="Run now"]')).click();

		const run = await browser.waitUntil(
			async () => {
				const r = await browser.execute(async () => {
					const invoke = window.__TAURI_INTERNALS__.invoke;
					const jobs = await invoke('db_list_jobs');
					const job = jobs.find((j) => j.name === 'Weather digest');
					if (!job) return null;
					const runs = await invoke('db_list_job_runs', { jobId: job.id });
					return runs[0] ? invoke('db_get_job_run', { runId: runs[0].id }) : null;
				});
				return r && r.status === 'succeeded' ? r : false;
			},
			{ timeout: 60_000, timeoutMsg: 'the research run never succeeded' }
		);

		expect(run.steps.map((s) => [s.status, s.output])).toEqual([
			['succeeded', 'Lisbon today: sunny, 21 °C, light wind.'],
			['succeeded', 'In short: sunny and mild.']
		]);
		await (await byText('In short: sunny and mild.')).waitForDisplayed({ timeout: 15_000 });

		// The second step was given the first step's output.
		const requests = await (await fetch(`${FAKE_LLM}/__requests`)).json();
		const second = requests.find((r) => JSON.stringify(r.messages).includes('Summarise it'));
		expect(JSON.stringify(second?.messages)).toContain('21 °C');
	});
});
