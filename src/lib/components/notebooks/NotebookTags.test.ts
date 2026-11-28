import { describe, it, expect, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import NotebookTags from './NotebookTags.svelte';

const tags = Array.from({ length: 30 }, (_, i) => ({ tag: `tag${i}`, count: 30 - i }));

describe('NotebookTags', () => {
	it('shows the most used tags and the rest behind +N more', () => {
		render(NotebookTags, { tags, active: null, onpick: vi.fn() });
		expect(screen.getByRole('button', { name: 'tag0' })).toBeTruthy();
		expect(screen.queryByRole('button', { name: 'tag20' })).toBeNull();
		expect(screen.getByRole('button', { name: '+22 more' })).toBeTruthy();
	});

	it('keeps the active tag in the row, and a click clears it', async () => {
		const onpick = vi.fn();
		render(NotebookTags, { tags, active: 'tag20', onpick });
		await fireEvent.click(screen.getByRole('button', { name: 'tag20' }));
		expect(onpick).toHaveBeenCalledWith(null);
	});

	it('finds a hidden tag in the filter box and picks it with Enter', async () => {
		const onpick = vi.fn();
		render(NotebookTags, { tags, active: null, onpick });
		await fireEvent.click(screen.getByRole('button', { name: '+22 more' }));
		const box = screen.getByRole('searchbox', { name: 'Find a tag' });
		await fireEvent.input(box, { target: { value: 'tag25' } });
		await fireEvent.keyDown(box, { key: 'Enter' });
		expect(onpick).toHaveBeenCalledWith('tag25');
		expect(screen.queryByRole('searchbox', { name: 'Find a tag' })).toBeNull();
	});

	it('closes the filter box with Escape', async () => {
		render(NotebookTags, { tags, active: null, onpick: vi.fn() });
		await fireEvent.click(screen.getByRole('button', { name: '+22 more' }));
		await fireEvent.keyDown(screen.getByRole('searchbox', { name: 'Find a tag' }), {
			key: 'Escape'
		});
		expect(screen.queryByRole('searchbox', { name: 'Find a tag' })).toBeNull();
	});
});
