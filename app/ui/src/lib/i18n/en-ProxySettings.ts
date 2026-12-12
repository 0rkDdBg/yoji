import type { Dict } from '../i18n'

export default {
  '设了代理，看信时远程图片自动经它加载，发件人看到的是代理的地址，不是你的。追踪像素照样不取。':
    'With a proxy, remote images load through it by themselves as you read, and the sender sees the proxy’s address, not yours. Tracking pixels are still not fetched.',
  '不设的话图片不自动加载，按 {0} 直连加载（发件人能看到你的 IP）。':
    'Without one, images don’t load by themselves: press {0} to load them directly (the sender can see your IP).',
  空格: 'Space',
  'socks5://127.0.0.1:7890 或 http://127.0.0.1:7890': 'socks5://127.0.0.1:7890 or http://127.0.0.1:7890',
  '已保存，但是：{0}。': 'Saved, but: {0}.',
  '代理要用全局模式，或者开一个固定走节点的端口：按规则分流的话，国内网站的图片会直连。':
    'Use the proxy in global mode, or open a port that always goes through one node: with rule-based routing, images from sites in China go direct.',
  '保存时会经代理和直连各访问一次 ip.3322.net，看出口是不是同一个地址。设置只存在这台电脑上；图片会用掉代理的流量，同一张图取过一次就存在本地。':
    'Saving visits ip.3322.net once through the proxy and once directly, to see whether both come out at the same address. The setting is kept on this computer only; images use the proxy’s traffic, and an image fetched once is kept locally.',
  知道了: 'Got it',
  不用代理: 'No proxy',
  '正在核对代理…': 'Checking the proxy…',
  '图片经 {0} 自动加载。{1}': 'Images load through {0} by themselves. {1}',
  '已去掉图片代理：图片不再自动加载': 'Image proxy removed: images no longer load by themselves',
} satisfies Dict
