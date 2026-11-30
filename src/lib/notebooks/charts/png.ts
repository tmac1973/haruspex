/** A chart's SVG drawn on a canvas, for exports that only take pictures. */

/** `svg` as a PNG data URL, `scale` times its size for sharp print. */
export function svgToPng(svg: string, width: number, height: number, scale = 2): Promise<string> {
	return new Promise((resolve, reject) => {
		const img = new Image();
		const fail = () => reject(new Error('The chart could not be drawn as a picture.'));
		// An image that never loads must not hold an export up.
		const timer = setTimeout(fail, 5000);
		img.onload = () => {
			clearTimeout(timer);
			try {
				const canvas = document.createElement('canvas');
				canvas.width = Math.round(width * scale);
				canvas.height = Math.round(height * scale);
				const ctx = canvas.getContext('2d');
				if (!ctx) return fail();
				ctx.fillStyle = '#ffffff';
				ctx.fillRect(0, 0, canvas.width, canvas.height);
				ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
				resolve(canvas.toDataURL('image/png'));
			} catch {
				// A canvas the browser won't read back must not hold the export up.
				fail();
			}
		};
		img.onerror = () => {
			clearTimeout(timer);
			fail();
		};
		img.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
	});
}
