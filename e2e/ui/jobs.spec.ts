import { test, expect } from './fixtures';

// Runs are haruspex-core's, which this suite has none of: a run of a job is
// tested against the built app (e2e/app/specs/research.e2e.mjs).
test('a research job is created and saved with its steps', async ({ app }) => {
	await app
		.getByRole('tab', { name: 'Jobs' })
		.or(app.getByRole('button', { name: 'Jobs' }))
		.first()
		.click();
	await app.getByRole('button', { name: '+ New' }).click();

	await app.getByPlaceholder('Morning headlines').fill('Weather digest');
	// One editor section is open at a time; a new job opens at Basics.
	await app.getByRole('button', { name: /^Steps/ }).click();
	await app.getByPlaceholder('What should this step do?').fill('Find the weather in Lisbon.');
	await app.getByRole('button', { name: '+ Add step' }).click();
	await app.getByPlaceholder(/previous step’s output/).fill('Summarise it in one line.');
	await app.getByRole('button', { name: 'Save' }).click();

	await expect(app.getByText(/2 steps/).first()).toBeVisible();
	await expect(app.getByTitle(/^Run now/)).toBeEnabled();
	const steps = await app.evaluate(
		() => window.__e2e!.calls.findLast((c) => c.cmd === 'db_replace_job_steps')?.args?.steps
	);
	expect(steps).toEqual([
		{ prompt: 'Find the weather in Lisbon.', deep_research: false },
		{ prompt: 'Summarise it in one line.', deep_research: false }
	]);
});
