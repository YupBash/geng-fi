// InnerTube client definitions copied from yt-dlp master (yt_dlp/extractor/youtube/_base.py,
// last _base.py commit 7940e14e3f, 2026-11-19).
'use strict';

const BROWSER_UA = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36';

const CLIENTS = {
  visionos: {
    id: 101,
    ctx: {
      clientName: 'VISIONOS',
      clientVersion: '1.02',
      deviceMake: 'Apple',
      deviceModel: 'RealityDevice17,1',
      userAgent: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15',
      osName: 'visionOS',
      osVersion: '26.5.23O471',
    },
  },
  ios_producer: {
    id: 92,
    ctx: {
      clientName: 'IOS_PRODUCER',
      clientVersion: '0.147.945',
      deviceMake: 'Apple',
      deviceModel: 'iPhone16,2',
      userAgent: 'com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)',
      osName: 'iPhone',
      osVersion: '18.3.2.22D82',
    },
  },
  android_vr: {
    id: 28,
    ctx: {
      clientName: 'ANDROID_VR',
      clientVersion: '1.65.10',
      deviceMake: 'Oculus',
      deviceModel: 'Quest 3',
      androidSdkVersion: 32,
      userAgent: 'com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip',
      osName: 'Android',
      osVersion: '12L',
    },
  },
  ios: {
    id: 5,
    ctx: {
      clientName: 'IOS',
      clientVersion: '21.26.4',
      deviceMake: 'Apple',
      deviceModel: 'iPhone16,2',
      userAgent: 'com.google.ios.youtube/21.26.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)',
      osName: 'iPhone',
      osVersion: '18.3.2.22D82',
    },
  },
  android: {
    id: 3,
    ctx: {
      clientName: 'ANDROID',
      clientVersion: '21.26.364',
      androidSdkVersion: 30,
      userAgent: 'com.google.android.youtube/21.26.364 (Linux; U; Android 11) gzip',
      osName: 'Android',
      osVersion: '11',
    },
  },
  tv_samsung: {
    id: 7,
    ctx: {
      clientName: 'TVHTML5',
      clientVersion: '5.20260707',
      deviceMake: 'Samsung',
      deviceModel: 'UKS9800',
      userAgent: 'Mozilla/5.0 (SMART-TV; Linux; Tizen 2.4.0) AppleWebKit/538.1 (KHTML, like Gecko) Version/2.4.0 TV Safari/538.1',
      osName: 'Tizen',
      osVersion: '2.4.0',
    },
  },
  tv: {
    id: 7,
    ctx: {
      clientName: 'TVHTML5',
      clientVersion: '7.20260707.07.00',
      userAgent: 'Mozilla/5.0 (ChromiumStylePlatform) Cobalt/25.lts.30.1034943-gold (unlike Gecko), Unknown_TV_Unknown_0/Unknown (Unknown, Unknown)',
    },
  },
  tv_simply: {
    id: 75,
    ctx: { clientName: 'TVHTML5_SIMPLY', clientVersion: '1.0' },
  },
  web_music: {
    host: 'music.youtube.com',
    id: 67,
    ctx: { clientName: 'WEB_REMIX', clientVersion: '1.20260707.12.00' },
  },
  mweb: {
    id: 2,
    ctx: {
      clientName: 'MWEB',
      clientVersion: '2.20260708.05.00',
      userAgent: 'Mozilla/5.0 (iPad; CPU OS 16_7_10 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/16.6 Mobile/15E148 Safari/604.1,gzip(gfe)',
    },
  },
  web_embedded: {
    id: 56,
    ctx: {
      clientName: 'WEB_EMBEDDED_PLAYER',
      clientVersion: '2.20260708.00.00',
      userAgent: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/15.5 Safari/605.1.15,gzip(gfe)',
    },
    thirdParty: { embedUrl: 'https://www.reddit.com/' },
  },
};

// Builds the exact request (url, headers, body) yt-dlp would send for a player call, minus
// signatureTimestamp / PO tokens / cookies.
function buildPlayerRequest(key, videoId, { visitorData, apiHost, sts } = {}) {
  const c = CLIENTS[key];
  if (!c) throw new Error('unknown client ' + key);
  const host = apiHost || c.host || 'www.youtube.com';
  const client = { ...c.ctx, hl: 'en', timeZone: 'UTC', utcOffsetMinutes: 0 };
  const context = { client };
  if (c.thirdParty) context.thirdParty = c.thirdParty;
  const body = {
    context,
    videoId,
    playbackContext: { contentPlaybackContext: sts ? { html5Preference: 'HTML5_PREF_WANTS', signatureTimestamp: Number(sts) } : { html5Preference: 'HTML5_PREF_WANTS' } },
    contentCheckOk: true,
    racyCheckOk: true,
  };
  const headers = {
    'User-Agent': c.ctx.userAgent || BROWSER_UA,
    'Content-Type': 'application/json',
    Accept: '*/*',
    'Accept-Encoding': 'gzip',
    'X-YouTube-Client-Name': String(c.id),
    'X-YouTube-Client-Version': c.ctx.clientVersion,
    Origin: 'https://' + (c.host || 'www.youtube.com'),
  };
  if (visitorData) headers['X-Goog-Visitor-Id'] = visitorData;
  return { url: `https://${host}/youtubei/v1/player?prettyPrint=false`, headers, body };
}

module.exports = { CLIENTS, buildPlayerRequest, BROWSER_UA };
