// ==UserScript==
// @name         ReManga: токен для Aidoku
// @namespace    https://github.com/Hron1st/aidoku-sources
// @version      1.0.0
// @description  Кнопка на remanga.org: копирует токен входа для источника ReManga в Aidoku
// @match        https://remanga.org/*
// @grant        GM_setClipboard
// @grant        GM_xmlhttpRequest
// @grant        GM_registerMenuCommand
// @connect      api.remanga.org
// @run-at       document-idle
// @noframes
// @homepageURL  https://github.com/Hron1st/aidoku-sources
// @downloadURL  https://raw.githubusercontent.com/Hron1st/aidoku-sources/main/userscripts/remanga-token.user.js
// @updateURL    https://raw.githubusercontent.com/Hron1st/aidoku-sources/main/userscripts/remanga-token.user.js
// ==/UserScript==

// Токен никуда не отправляется, кроме api.remanga.org для проверки входа.

(function () {
	'use strict';

	// Те же cookie, что читает источник, в том же порядке.
	const COOKIE_NAMES = [
		'auth:token',
		'auth:server-token',
		'token',
		'serverTokenV2',
		'serverToken',
		'server-token',
		'server_token',
		'access_token',
	];

	function readCookies() {
		const map = new Map();
		for (const part of document.cookie.split('; ')) {
			const i = part.indexOf('=');
			if (i > 0) map.set(part.slice(0, i), part.slice(i + 1));
		}
		return map;
	}

	function looksLikeToken(value) {
		return value.length >= 20 && /^[A-Za-z0-9\-_.=]+$/.test(value);
	}

	// Значение cookie бывает закодировано, в кавычках или в виде JSON.
	function tokenCandidates(raw) {
		const out = [];
		const push = (value) => {
			if (typeof value !== 'string') return;
			let v = value.trim();
			if (v.toLowerCase().startsWith('bearer ')) v = v.slice(7).trim();
			if (looksLikeToken(v) && !out.includes(v)) out.push(v);
		};
		let decoded = raw;
		try {
			decoded = decodeURIComponent(raw);
		} catch (_) {}
		for (const value of [raw, decoded]) {
			const trimmed = value.trim();
			push(trimmed);
			const unquoted = trimmed.replace(/^"+|"+$/g, '');
			push(unquoted);
			if (unquoted.startsWith('{')) {
				try {
					const json = JSON.parse(unquoted);
					for (const key of ['access_token', 'accessToken', 'token', 'value']) push(json[key]);
				} catch (_) {}
			}
		}
		return out;
	}

	function findTokens() {
		const cookies = readCookies();
		const tokens = [];
		for (const name of COOKIE_NAMES) {
			const raw = cookies.get(name);
			if (!raw) continue;
			for (const token of tokenCandidates(raw)) {
				if (!tokens.includes(token)) tokens.push(token);
			}
		}
		return tokens;
	}

	// Возвращает ник, если токен рабочий, иначе null.
	function checkToken(token) {
		return new Promise((resolve) => {
			GM_xmlhttpRequest({
				method: 'GET',
				url: 'https://api.remanga.org/api/users/current/',
				headers: {
					Accept: 'application/json',
					Authorization: 'Bearer ' + token,
				},
				timeout: 15000,
				onload: (response) => {
					if (response.status !== 200) return resolve(null);
					try {
						const content = JSON.parse(response.responseText).content;
						resolve(content ? content.username || '' : null);
					} catch (_) {
						resolve(null);
					}
				},
				onerror: () => resolve(null),
				ontimeout: () => resolve(null),
			});
		});
	}

	let toastTimer = 0;
	function toast(text, ok) {
		let box = document.getElementById('aidoku-token-toast');
		if (!box) {
			box = document.createElement('div');
			box.id = 'aidoku-token-toast';
			Object.assign(box.style, {
				position: 'fixed',
				right: '16px',
				bottom: '72px',
				maxWidth: '360px',
				padding: '10px 14px',
				borderRadius: '10px',
				font: '14px/1.4 system-ui, sans-serif',
				color: '#fff',
				zIndex: 2147483647,
				boxShadow: '0 4px 16px rgba(0,0,0,.3)',
				whiteSpace: 'pre-line',
			});
			document.body.appendChild(box);
		}
		box.style.background = ok ? '#1f7a3a' : '#9b2c2c';
		box.textContent = text;
		box.style.display = 'block';
		clearTimeout(toastTimer);
		toastTimer = setTimeout(() => (box.style.display = 'none'), 8000);
	}

	async function copyToken() {
		const tokens = findTokens();
		if (tokens.length === 0) {
			toast(
				'Токен не найден.\nВойди в аккаунт на remanga.org и нажми ещё раз.\n' +
					'Если ты уже вошёл, сайт прячет токен от скриптов. Тогда возьми его вручную: F12 → Application → Cookies → auth:token.',
				false,
			);
			return;
		}
		toast('Проверяю токен…', true);
		for (const token of tokens) {
			const name = await checkToken(token);
			if (name !== null) {
				GM_setClipboard(token, 'text');
				toast(
					'Токен скопирован' + (name ? ' (' + name + ')' : '') +
						'.\nВставь его в Aidoku: настройки ReManga → «Токен».',
					true,
				);
				return;
			}
		}
		// Проверка не прошла (сеть или API), но токен есть: всё равно отдаём первый.
		GM_setClipboard(tokens[0], 'text');
		toast(
			'Токен скопирован, но проверить его не удалось.\nВставь в Aidoku и посмотри «Статус». Если вход не выполнен, выйди и войди на сайте заново.',
			false,
		);
	}

	function addButton() {
		if (document.getElementById('aidoku-token-button')) return;
		const button = document.createElement('button');
		button.id = 'aidoku-token-button';
		button.type = 'button';
		button.textContent = 'Токен для Aidoku';
		Object.assign(button.style, {
			position: 'fixed',
			right: '16px',
			bottom: '16px',
			padding: '10px 14px',
			border: 'none',
			borderRadius: '10px',
			background: '#5b4bd6',
			color: '#fff',
			font: '600 14px system-ui, sans-serif',
			cursor: 'pointer',
			zIndex: 2147483647,
			boxShadow: '0 4px 16px rgba(0,0,0,.3)',
		});
		button.addEventListener('click', copyToken);
		document.body.appendChild(button);
	}

	GM_registerMenuCommand('Скопировать токен для Aidoku', copyToken);
	addButton();
	// Сайт перерисовывает страницу без перезагрузки: вернуть кнопку, если её убрали.
	new MutationObserver(addButton).observe(document.body, { childList: true });
})();
