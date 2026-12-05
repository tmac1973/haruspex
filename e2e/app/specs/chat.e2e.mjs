import {
	REMOTE,
	seed,
	sendChat,
	useScenario,
	byText,
	textShown,
	FAKE_LLM,
	llmRequests,
	role
} from '../helpers.mjs';

/** Chat turns run in haruspex-core, against the fake LLM. */
describe('chat in the real app', () => {
	it('sends a message and shows the scripted, streamed answer', async () => {
		await useScenario('chat-hello');
		await seed(REMOTE);
		await sendChat('hello there');
		await (await byText('Hello from the fake model.')).waitForDisplayed({ timeout: 30_000 });

		// The app sent the user's words, and a system prompt ahead of them.
		const [first] = await llmRequests();
		expect(first.stream).toBe(true);
		expect(first.messages[0].role).toBe('system');
		expect(JSON.stringify(first.messages.at(-1))).toContain('hello there');
	});

	it('shows a scripted tool call as its step, then the answer', async () => {
		await useScenario('web-search');
		// The fake answers as a SearXNG instance, so the search stays on this machine.
		await seed({ ...REMOTE, searchProvider: 'searxng', searxngUrl: FAKE_LLM });
		await sendChat('search for the bronze liver');
		await (await byText("bronze model of a sheep's liver")).waitForDisplayed({ timeout: 30_000 });
		await textShown('haruspex bronze liver');

		// The search ran, and its result went back to the model.
		const requests = await llmRequests();
		const tool = requests[1]?.messages.at(-1);
		expect(tool?.role).toBe('tool');
		expect(String(tool?.content)).toContain('example.com/piacenza-liver');
	});

	it('marks an answer core stopped early, with Continue', async () => {
		// The model asks for the same search again and again.
		await useScenario('chat-stuck');
		await seed({ ...REMOTE, searchProvider: 'searxng', searxngUrl: FAKE_LLM });
		await sendChat('keep searching for the bronze liver');

		// Core pauses when it sees the repeats; wrapping up ends the turn with
		// an answer, which says the turn was stopped.
		await (await role('button', 'Wrap up now', 'exact', 30_000)).click();
		await textShown('Here is what the searches found so far.', 30_000);
		await textShown('Stopped early');
		await role('button', 'Continue');
	});
});
