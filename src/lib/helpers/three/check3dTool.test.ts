import { describe, expect, it } from 'vitest';
import { CHECK_3D_DESCRIPTION, CHECK_3D_PARAMETERS } from '3d_model_checker_core/three/callArgs';
import tool from './check3dTool.json';

describe('check3dTool.json', () => {
	it('matches callArgs.ts (regenerate with `npm run export:check3d-tool`)', () => {
		expect(tool).toEqual({
			name: 'check_3d',
			description: CHECK_3D_DESCRIPTION,
			parameters: CHECK_3D_PARAMETERS
		});
	});
});
