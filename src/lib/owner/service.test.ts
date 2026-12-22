import { describe, expect, it } from 'vitest';
import { linkHost } from './service.ts';

describe('linkHost', () => {
	it('reads an address typed without a scheme as https', () => {
		expect(linkHost('box.lan')).toBe('box.lan');
		expect(linkHost('  box.lan:8443  ')).toBe('box.lan');
	});

	it('drops the port, the path and a trailing dot', () => {
		expect(linkHost('https://box.lan:8443/')).toBe('box.lan');
		expect(linkHost('https://chat.example.com./guest')).toBe('chat.example.com');
	});

	it('lowercases the host', () => {
		expect(linkHost('https://Box.LAN')).toBe('box.lan');
	});

	it('keeps an IP address, without IPv6 brackets', () => {
		expect(linkHost('https://192.168.1.20:8443')).toBe('192.168.1.20');
		expect(linkHost('https://[fd00::1]:8443')).toBe('fd00::1');
	});

	it('gives nothing for an empty or unreadable address', () => {
		expect(linkHost('')).toBeNull();
		expect(linkHost('   ')).toBeNull();
		expect(linkHost('https://')).toBeNull();
	});
});
