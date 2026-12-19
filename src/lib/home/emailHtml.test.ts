import { describe, expect, it } from 'vitest';
import { linkTarget, prepareEmailHtml } from './emailHtml.ts';

function parse(html: string): Document {
	return new DOMParser().parseFromString(prepareEmailHtml(html), 'text/html');
}

describe('prepareEmailHtml', () => {
	it('puts its own policy first in the head', () => {
		const doc = parse('<html><head><title>x</title></head><body><p>Hi</p></body></html>');
		const first = doc.head.firstElementChild;
		expect(first?.getAttribute('http-equiv')).toBe('Content-Security-Policy');
		expect(first?.getAttribute('content')).toContain("default-src 'none'");
		expect(doc.body.textContent).toContain('Hi');
	});

	it('drops scripts, frames, style sheets, refreshes and the sender’s own meta tags', () => {
		const doc = parse(
			'<head><meta http-equiv="refresh" content="0;url=https://x.test"><link rel="stylesheet" href="https://x.test/a.css"><base href="https://x.test/"></head>' +
				'<body><script>alert(1)</script><iframe src="https://x.test"></iframe><object></object><p>Kept</p></body>'
		);
		expect(doc.querySelectorAll('script, iframe, object, link, base').length).toBe(0);
		// Only the policy we add is left.
		expect(doc.querySelectorAll('meta').length).toBe(1);
		expect(doc.body.textContent).toContain('Kept');
	});

	it('removes event handlers', () => {
		const doc = parse('<p onclick="x()" onmouseover="y()">Hi</p>');
		const p = doc.querySelector('p');
		expect(p?.getAttribute('onclick')).toBeNull();
		expect(p?.getAttribute('onmouseover')).toBeNull();
	});

	it('keeps pictures sent in the message and blanks ones on the web', () => {
		const doc = parse(
			'<img id="a" src="data:image/png;base64,AAAA"><img id="b" src="https://track.test/p.gif" alt="Logo" srcset="https://x.test/2x.png 2x"><td background="https://x.test/bg.png"></td>'
		);
		expect(doc.getElementById('a')?.getAttribute('src')).toBe('data:image/png;base64,AAAA');
		const b = doc.getElementById('b');
		expect(b?.getAttribute('src')).toBeNull();
		expect(b?.getAttribute('srcset')).toBeNull();
		expect(b?.getAttribute('alt')).toBe('Logo');
		expect(doc.querySelector('[background]')).toBeNull();
	});
});

describe('linkTarget', () => {
	it('finds the web link around the clicked element', () => {
		const doc = new DOMParser().parseFromString(
			'<a href=" https://example.com/x "><span id="s">go</span></a><a id="m" href="mailto:a@b.c">m</a><a id="j" href="javascript:x()">j</a>',
			'text/html'
		);
		expect(linkTarget(doc.getElementById('s'))).toBe('https://example.com/x');
		expect(linkTarget(doc.getElementById('m'))).toBeNull();
		expect(linkTarget(doc.getElementById('j'))).toBeNull();
		expect(linkTarget(doc.body)).toBeNull();
	});
});
