import { describe, it, expect, afterEach } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/svelte';
import { tick } from 'svelte';
import UserQuestionModal from './UserQuestionModal.svelte';
import {
	askUserQuestion,
	cancelUserQuestion,
	getPendingQuestion
} from '#lib/stores/userQuestion.svelte.ts';
import {
	closeImageViewer,
	getImageViewer,
	openImageViewer,
	type ViewerImage
} from '#lib/stores/imageViewer.svelte.ts';

afterEach(() => {
	closeImageViewer();
	cancelUserQuestion();
});

async function ask(req: { question: string; body?: string; images?: ViewerImage[] }) {
	render(UserQuestionModal);
	askUserQuestion({ ...req, options: [{ label: 'Approve' }] }).catch(() => {});
	await tick();
}

describe('UserQuestionModal', () => {
	it('puts only the question in the heading, and the body as markdown below it', async () => {
		await ask({
			question: "Here's the plan outline — 2 phase(s).",
			body: '**Phase 01 — One**\n\nfirst\n\n**Phase 02 — Two**\n\nsecond'
		});
		const heading = screen.getByRole('heading', { level: 2 });
		expect(heading.textContent).toBe("Here's the plan outline — 2 phase(s).");
		const strong = screen.getByText('Phase 01 — One');
		expect(strong.tagName).toBe('STRONG');
		screen.getByText('second');
	});

	it('offers an option the model repeats once', async () => {
		render(UserQuestionModal);
		const options = [{ label: 'Yes', description: 'first' }, { label: 'No' }, { label: 'Yes' }];
		askUserQuestion({ question: 'Pick one', options }).catch(() => {});
		await tick();
		expect(screen.getAllByRole('button', { name: /^(Yes|No)/ })).toHaveLength(2);
		screen.getByText('first');
	});

	it('renders no body when there is none', async () => {
		await ask({ question: 'Pick one' });
		expect(document.querySelector('.qbody-text')).toBeNull();
	});

	it('does not run a script in the body', async () => {
		await ask({ question: 'Pick one', body: 'hi <script>window.__pwned = 1</script>' });
		expect(document.querySelector('.qbody-text script')).toBeNull();
		expect((window as unknown as { __pwned?: number }).__pwned).toBeUndefined();
	});
});

describe('UserQuestionModal with pictures', () => {
	const stills = [
		{ src: 'haruspex-img://localhost/a', alt: 'snow' },
		{ src: 'haruspex-img://localhost/b', alt: 'forest' },
		{ src: 'haruspex-img://localhost/c', alt: 'forest, clip 9' }
	];

	it('shows the stills as thumbnails, and opens the viewer at the one clicked', async () => {
		await ask({ question: 'Approve them?', images: stills });
		const thumbs = document.querySelectorAll('.strip img');
		expect([...thumbs].map((t) => t.getAttribute('alt'))).toEqual([
			'snow',
			'forest',
			'forest, clip 9'
		]);
		await fireEvent.click(screen.getByRole('button', { name: 'View forest' }));
		expect(getImageViewer()?.index).toBe(1);
		expect(getImageViewer()?.images).toHaveLength(3);
	});

	it('opens the viewer on the first still from its button', async () => {
		await ask({ question: 'Approve them?', images: stills });
		await fireEvent.click(screen.getByRole('button', { name: 'View all 3 stills' }));
		expect(getImageViewer()?.index).toBe(0);
	});

	it('shows no strip without pictures', async () => {
		await ask({ question: 'Pick one' });
		expect(document.querySelector('.strip')).toBeNull();
	});
});

describe("UserQuestionModal and an MCP server's question", () => {
	async function serverAsks(options: string[] = []) {
		render(UserQuestionModal);
		const answer = askUserQuestion({
			question: 'Which project?',
			options: options.map((label) => ({ label })),
			askedBy: 'Tracker',
			decline: "Don't answer"
		});
		await tick();
		return { answer };
	}

	it('says which server asks, and opens on the text box when there is nothing to pick', async () => {
		const { answer } = await serverAsks();
		screen.getByText('Tracker asks');
		expect(screen.queryByText('Write your own answer')).toBeNull();
		await fireEvent.input(screen.getByRole('textbox'), { target: { value: ' haruspex ' } });
		await fireEvent.click(screen.getByText('Submit'));
		await expect(answer).resolves.toEqual({ kind: 'freeText', text: 'haruspex' });
	});

	it('turns the question down from its own button, whatever is picked', async () => {
		const { answer } = await serverAsks(['main', 'next']);
		await fireEvent.click(screen.getByText('main'));
		await fireEvent.click(screen.getByText("Don't answer"));
		await expect(answer).resolves.toEqual({ kind: 'selected', labels: ["Don't answer"] });
	});

	it("shows neither for a question of Haruspex's own", async () => {
		await ask({ question: 'Pick one' });
		expect(screen.queryByText(/ asks$/)).toBeNull();
		expect(screen.queryByText("Don't answer")).toBeNull();
		screen.getByText('Write your own answer');
	});
});

describe('UserQuestionModal and Escape', () => {
	it('cancels the question on Escape', async () => {
		await ask({ question: 'Approve them?' });
		await fireEvent.keyDown(window, { key: 'Escape' });
		expect(getPendingQuestion()).toBeNull();
	});

	// A still enlarged from the question: Escape closes the picture, not the run.
	it('leaves the question alone while a picture is enlarged', async () => {
		await ask({ question: 'Approve them?' });
		openImageViewer([{ src: 'haruspex-img://localhost/abc', alt: 'opening' }]);
		await fireEvent.keyDown(window, { key: 'Escape' });
		expect(getPendingQuestion()?.question).toBe('Approve them?');
	});
});

describe('UserQuestionModal multi-select', () => {
	async function askMany() {
		render(UserQuestionModal);
		const answer = askUserQuestion({
			question: 'Which features?',
			options: [{ label: 'Saves' }, { label: 'Leaderboard' }, { label: 'Sound' }],
			allowMultiple: true
		});
		await tick();
		// Wrapped: returned bare from an async function, the promise would be
		// adopted and the caller would wait for the answer itself.
		return { answer };
	}

	it('ticks several options and submits them all', async () => {
		const { answer } = await askMany();
		await fireEvent.click(screen.getByText('Saves'));
		await fireEvent.click(screen.getByText('Sound'));
		await fireEvent.click(screen.getByText('Submit'));
		await expect(answer).resolves.toEqual({ kind: 'selected', labels: ['Saves', 'Sound'] });
	});

	it('unticks an option clicked twice', async () => {
		const { answer } = await askMany();
		await fireEvent.click(screen.getByText('Saves'));
		await fireEvent.click(screen.getByText('Leaderboard'));
		await fireEvent.click(screen.getByText('Saves'));
		await fireEvent.click(screen.getByText('Submit'));
		await expect(answer).resolves.toEqual({ kind: 'selected', labels: ['Leaderboard'] });
	});

	it('keeps the ticks when the user adds something of their own', async () => {
		const { answer } = await askMany();
		await fireEvent.click(screen.getByText('Saves'));
		await fireEvent.click(screen.getByText('Add something else'));
		const box = screen.getByPlaceholderText('Type your answer…') as HTMLTextAreaElement;
		await fireEvent.input(box, { target: { value: 'a pause menu' } });
		expect(screen.getByText('Saves').closest('button')?.getAttribute('aria-pressed')).toBe('true');
		await fireEvent.click(screen.getByText('Submit'));
		await expect(answer).resolves.toEqual({
			kind: 'selected',
			labels: ['Saves'],
			note: 'a pause menu'
		});
	});

	it('sends typed text alone as a custom answer when nothing is ticked', async () => {
		const { answer } = await askMany();
		await fireEvent.click(screen.getByText('Add something else'));
		await fireEvent.input(screen.getByPlaceholderText('Type your answer…'), {
			target: { value: 'none of these' }
		});
		await fireEvent.click(screen.getByText('Submit'));
		await expect(answer).resolves.toEqual({ kind: 'freeText', text: 'none of these' });
	});

	it('still clears the pick when a single-choice question gets a typed answer', async () => {
		render(UserQuestionModal);
		const answer = askUserQuestion({
			question: 'One?',
			options: [{ label: 'A' }, { label: 'B' }]
		});
		await tick();
		await fireEvent.click(screen.getByText('A'));
		await fireEvent.click(screen.getByText('Write your own answer'));
		await fireEvent.input(screen.getByPlaceholderText('Type your answer…'), {
			target: { value: 'C' }
		});
		await fireEvent.click(screen.getByText('Submit'));
		await expect(answer).resolves.toEqual({ kind: 'freeText', text: 'C' });
	});
});
