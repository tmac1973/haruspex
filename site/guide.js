// The guide's pages (scripts/build-guide.mjs): the box that filters the page
// list by title, and the page list's menu on narrow screens. Without it the
// box stays hidden and every page is still linked.
const list = document.querySelector('.guide-groups');
const filter = document.querySelector('.guide-filter');
const input = filter.querySelector('input');
const status = filter.querySelector('p');
const folds = [...list.querySelectorAll('details')];
const openAtFirst = new Set(folds.filter((d) => d.open));

function applyFilter() {
	const words = input.value.toLowerCase().split(/\s+/).filter(Boolean);
	let found = 0;
	for (const group of list.querySelectorAll('.guide-group')) {
		let inGroup = 0;
		for (const item of group.querySelectorAll('li')) {
			const title = item.textContent.toLowerCase();
			item.hidden = !words.every((w) => title.includes(w));
			if (!item.hidden) inGroup++;
		}
		group.hidden = inGroup === 0;
		found += inGroup;
	}
	for (const d of folds) {
		d.open = words.length ? d.querySelector('li:not([hidden])') !== null : openAtFirst.has(d);
	}
	list.classList.toggle('filtering', words.length > 0);
	status.textContent = found ? '' : 'No page has that in its title.';
}

filter.hidden = false;
input.addEventListener('input', applyFilter);
// The browser may fill the box in again after Back.
if (input.value) applyFilter();

// The summary that opens the menu shows only on narrow screens.
const menu = document.querySelector('.guide-menu');
if (menu) {
	matchMedia('(min-width: 50rem)').addEventListener('change', (e) => {
		menu.open = e.matches;
	});
}
