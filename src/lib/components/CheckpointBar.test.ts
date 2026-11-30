import { describe, it, expect, vi } from 'vitest';
import { render, fireEvent } from '@testing-library/svelte';
import CheckpointBar from './CheckpointBar.svelte';

describe('CheckpointBar', () => {
	it('renders step_limit copy using stepIncrement (not cumulative stepBudget) and wires all 3 buttons', async () => {
		const onContinue = vi.fn();
		const onUnlimited = vi.fn();
		const onWrapUp = vi.fn();

		const { getByText, getByRole } = render(CheckpointBar, {
			props: {
				event: { kind: 'step_limit', stepsTaken: 30, stepBudget: 30, stepIncrement: 15 },
				onContinue,
				onUnlimited,
				onWrapUp
			}
		});

		expect(getByRole('status').textContent).toContain('Paused at 30 steps');
		expect(getByRole('status').textContent).toContain('Send a message below to steer');

		await fireEvent.click(getByText('Continue (+15)'));
		expect(onContinue).toHaveBeenCalledOnce();

		await fireEvent.click(getByText('Keep going (no limit)'));
		expect(onUnlimited).toHaveBeenCalledOnce();

		await fireEvent.click(getByText('Wrap up now'));
		expect(onWrapUp).toHaveBeenCalledOnce();
	});

	it('renders stuck copy without the Keep going button and wires Continue + Wrap up now', async () => {
		const onContinue = vi.fn();
		const onUnlimited = vi.fn();
		const onWrapUp = vi.fn();

		const { getByText, queryByText, getByRole } = render(CheckpointBar, {
			props: {
				event: {
					kind: 'stuck',
					reason: 'repeated_tool',
					detail: 'repeated fs_edit_text with the same arguments 3 times in a row',
					stepsTaken: 8
				},
				onContinue,
				onUnlimited,
				onWrapUp
			}
		});

		expect(getByRole('status').textContent).toContain(
			'Paused — repeated fs_edit_text with the same arguments 3 times in a row.'
		);
		expect(queryByText('Keep going (no limit)')).toBeNull();

		await fireEvent.click(getByText('Continue'));
		expect(onContinue).toHaveBeenCalledOnce();

		await fireEvent.click(getByText('Wrap up now'));
		expect(onWrapUp).toHaveBeenCalledOnce();
	});
});
