import type { Dict } from '../i18n'

export default {
  检查更新: 'Check for updates',
  '现在用的是 yoji {0}': 'You’re using yoji {0}',
  '{0}。': '{0}.',
  '正在看有没有新版本…': 'Checking for a new version…',
  '已经是最新的了。': 'You’re up to date.',
  再看一次: 'Check again',
  '{0} 发布': 'Released {0}',
  '下载后先核对签名，对得上才换；旧版本留在旁边（{0}.before-update）。':
    'The download’s signature is checked first, and it replaces this one only if it matches; the old version is kept alongside ({0}.before-update).',
  下载并重启: 'Download and restart',
  以后: 'Later',
  '正在下载 {0} / {1} MB…': 'Downloading {0} / {1} MB…',
  '正在下载 {0} MB…': 'Downloading {0} MB…',
  '已经换好了，重启就用上。': 'It’s in place; restart to use it.',
  '旧版本在 {0}，新的有问题可以换回去。': 'The old version is at {0}, to go back to if the new one has problems.',
  重启: 'Restart',
  '换好了。等正在发的信发完就重启…': 'In place. Restarting once the mail being sent is out…',
  再试一次: 'Try again',
  'yoji 开着时每天自动看一次，有了会提醒；在 view.toml 的 [update] 里改。':
    'While yoji is open it checks once a day and tells you when there is one; change this in [update] in view.toml.',
  '不会自己看；在 view.toml 的 [update] 里改。': 'It doesn’t check by itself; change this in [update] in view.toml.',
  '新版本没装上：{0}': 'The new version wasn’t installed: {0}',
  'yoji {0} 换好了，重启就用上': 'yoji {0} is in place; restart to use it',
} satisfies Dict
