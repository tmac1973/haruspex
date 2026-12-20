import { describe, expect, it } from 'vitest';
import { linkTarget, prepareEmailHtml, remotePictures } from './emailHtml.ts';

function parse(html: string, pictures?: Record<string, string>): Document {
	return new DOMParser().parseFromString(prepareEmailHtml(html, pictures), 'text/html');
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

	it('shows a web picture Rust fetched, and blanks the rest', () => {
		const doc = parse(
			'<img id="a" src=" https://x.test/a.png "><img id="b" src="//x.test/b.png"><img id="c" src="https://x.test/c.png">' +
				'<table><tr><td id="d" background="https://x.test/bg.png"></td></tr></table>',
			{
				'https://x.test/a.png': 'data:image/png;base64,QQ==',
				'https://x.test/b.png': 'data:image/png;base64,Qg==',
				'https://x.test/bg.png': 'data:image/png;base64,Rw=='
			}
		);
		expect(doc.getElementById('a')?.getAttribute('src')).toBe('data:image/png;base64,QQ==');
		expect(doc.getElementById('b')?.getAttribute('src')).toBe('data:image/png;base64,Qg==');
		expect(doc.getElementById('c')?.getAttribute('src')).toBeNull();
		expect(doc.getElementById('d')?.getAttribute('background')).toBe('data:image/png;base64,Rw==');
	});
});

describe('remotePictures', () => {
	it('lists each web picture once, and nothing sent in the message', () => {
		expect(
			remotePictures(
				'<img src="https://x.test/a.png"><img src="data:image/png;base64,AA"><img src="https://x.test/a.png">' +
					'<picture><source src="//x.test/b.webp"></picture><img src="cid:logo"><img src="/relative.png">' +
					'<table><tr><td background="http://x.test/bg.gif"></td></tr></table>'
			)
		).toEqual(['https://x.test/a.png', 'https://x.test/b.webp', 'http://x.test/bg.gif']);
	});

	it('finds none in a message without them', () => {
		expect(remotePictures('<p>Hi</p>')).toEqual([]);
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
