import { describe, it, expect } from 'vitest';
import { recipeGuide } from './prompts';

describe('recipeGuide', () => {
	it('ends with worked examples, each a JSON recipe', () => {
		const lines = recipeGuide();
		const examples = lines.slice(lines.indexOf('Examples:') + 1);
		expect(examples.length).toBeGreaterThan(0);
		for (const line of examples) {
			const recipe = JSON.parse(line.slice(line.indexOf(': ') + 2)) as { base?: unknown };
			expect(recipe.base).toBeDefined();
		}
	});
});
