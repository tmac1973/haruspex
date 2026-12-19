import { describe, expect, it, vi } from 'vitest';
import { createRawSnippet } from 'svelte';
import { fireEvent, render, screen } from '@testing-library/svelte';
import CardFrame from './CardFrame.svelte';
import type { CardSize } from '#lib/home/cardTypes.ts';

const children = createRawSnippet(() => ({ render: () => '<p>body</p>' }));

async function resize(size: CardSize, item: string): Promise<CardSize> {
	const onresize = vi.fn();
	render(CardFrame, { title: 'Card', size, onresize, onremove: () => {}, children });
	await fireEvent.click(screen.getByRole('button', { name: 'Card options' }));
	await fireEvent.click(screen.getByRole('menuitem', { name: item }));
	return onresize.mock.calls[0][0];
}

describe('CardFrame size menu', () => {
	it('makes a normal card wide', async () => {
		expect(await resize('normal', 'Wide')).toBe('wide');
	});

	it('makes a normal card tall', async () => {
		expect(await resize('normal', 'Tall')).toBe('tall');
	});

	it('makes a wide card tall and wide', async () => {
		expect(await resize('wide', 'Tall')).toBe('large');
	});

	it('makes a tall card tall and wide', async () => {
		expect(await resize('tall', 'Wide')).toBe('large');
	});

	it('takes the width off a tall and wide card', async () => {
		expect(await resize('large', 'Normal width')).toBe('tall');
	});

	it('takes the height off a tall and wide card', async () => {
		expect(await resize('large', 'Normal height')).toBe('wide');
	});
});

describe('CardFrame card items', () => {
	it("runs a card type's own item and closes the menu", async () => {
		const run = vi.fn();
		render(CardFrame, {
			title: 'Card',
			size: 'normal',
			items: [{ label: 'Inbox', run }],
			onremove: () => {},
			children
		});
		await fireEvent.click(screen.getByRole('button', { name: 'Card options' }));
		await fireEvent.click(screen.getByRole('menuitem', { name: 'Inbox' }));
		expect(run).toHaveBeenCalledOnce();
		expect(screen.queryByRole('menu')).toBeNull();
	});
});
