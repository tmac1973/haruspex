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

test('a job is renamed from its row menu, and the open editor takes the name', async ({ app }) => {
	await app
		.getByRole('tab', { name: 'Jobs' })
		.or(app.getByRole('button', { name: 'Jobs' }))
		.first()
		.click();
	await app.getByRole('button', { name: '+ New' }).click();
	await app.getByPlaceholder('Morning headlines').fill('Weather digest');
	await app.getByRole('button', { name: /^Steps/ }).click();
	await app.getByPlaceholder('What should this step do?').fill('Find the weather in Lisbon.');
	await app.getByRole('button', { name: 'Save' }).click();
	await expect(app.getByTitle(/^Run now/)).toBeEnabled();

	await app.locator('.job-list .row', { hasText: 'Weather digest' }).click({ button: 'right' });
	await app.getByRole('menuitem', { name: 'Rename' }).click();
	const box = app.getByRole('textbox', { name: 'Job name' });
	await box.fill('Lisbon weather');
	await box.press('Enter');

	await expect(app.locator('.job-list .row', { hasText: 'Lisbon weather' })).toBeVisible();
	const saved = await app.evaluate(
		() => window.__e2e!.calls.findLast((c) => c.cmd === 'db_update_job')?.args
	);
	expect(saved).toMatchObject({ input: { name: 'Lisbon weather' } });
	// The editor shows the new name, and has nothing unsaved.
	await app.getByRole('button', { name: /^Basics/ }).click();
	await expect(app.getByPlaceholder('Morning headlines')).toHaveValue('Lisbon weather');
	await expect(app.getByRole('button', { name: 'Duplicate' })).toBeEnabled();
});
