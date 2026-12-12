<script lang="ts">
  import { tick } from 'svelte'
  import { t, tr } from '../lib/i18n'
  import { accountColor, mail } from '../lib/state.svelte'
  import Icon from './Icon.svelte'
  const STATE: Record<string, string> = {
    connecting: t('连接中…'),
    syncing: t('同步中…'),
    idle: '',
    offline: t('离线'),
    auth_failed: t('登录被拒'),
    no_password: t('没有登录'),
  }
  const TOGETHER: Record<string, string> = {
    unified: t('所有账号的收件箱（g i）'),
    unread: t('所有收件箱里没读的信（g u）'),
    all_sent: t('所有账号的已发送（在合并视图里按 g s）'),
  }

  let nav: HTMLElement | undefined = $state()
  // Keep the open folder in view while j / k move through the folders.
  $effect(() => {
    void mail.mailboxId
    tick().then(() => nav?.querySelector('.current')?.scrollIntoView({ block: 'nearest' }))
  })
</script>

<nav class="side" class:active={mail.mode === 'folders'} class:pointing={mail.pointing} bind:this={nav}>
  <button class="compose" onclick={() => mail.run('compose.new')} title={mail.tip(t('写一封新邮件'), 'compose.new', 'list')}>
    <Icon name="compose" />
    <span>{t('写信')}</span>
    <kbd>{mail.keyOf('compose.new', 'list')}</kbd>
  </button>
  <div class="together">
    {#each mail.boxes.filter((b) => b.account_id === 0) as box (box.id)}
      <button class="box" class:current={box.id === mail.mailboxId} class:nodrop={!!mail.drag} onclick={() => mail.openMailbox(box.id)} title={TOGETHER[box.role ?? '']}>
        <span class="icon"><Icon name={box.role ?? 'folder'} /></span>
        <span class="name">{box.name}</span>
        {#if box.unread}<span class="count">{box.unread}</span>{/if}
      </button>
    {/each}
  </div>
  {#each mail.accounts as account (account.id)}
    <!-- Dragged mail can go to its own account's folders, shown during the drag. -->
    {@const open = account.id === mail.unfoldedAccount || account.id === mail.drag?.account}
    {@const inbox = mail.boxes.find((b) => b.account_id === account.id && b.role === 'inbox')}
    <div class="acct">
      <button
        class="account"
        onclick={() => inbox && mail.openMailbox(inbox.id)}
        oncontextmenu={(e) => {
          e.preventDefault()
          mail.accountMenu({ x: e.clientX, y: e.clientY }, account.id)
        }}
        title={t`打开 ${account.email} 的收件箱`}
      >
        {#if mail.accounts.length > 1}
          <span class="dot" class:bar={mail.viewConfig.accounts.bar} style:background={accountColor(account.id).mark}></span>
        {/if}
        <span class="email">{account.email}</span>
        {#if STATE[account.state]}
          <span class="state" class:bad={account.state !== 'connecting' && account.state !== 'syncing'} title={tr(account.error ?? '')}>
            {STATE[account.state]}
          </span>
        {/if}
        {#if !open && inbox?.unread}<span class="count">{inbox.unread}</span>{/if}
      </button>
      <button class="more" aria-label={t`${account.email} 的设置`} title={t('账号设置、授权码、删除账号')} onclick={(e) => mail.accountMenu(e.currentTarget, account.id)}>
        <Icon name="more" size={14} />
      </button>
    </div>
    {#if account.state === 'auth_failed' || account.state === 'no_password'}
      <button class="fix" onclick={() => { mail.passwordFor = account.id; mail.overlay = 'setup' }}>
        {account.auth === 'password' ? t('重新输入授权码') : t('重新登录')}
      </button>
    {/if}
    {#if open}
      {#each mail.boxes.filter((b) => b.account_id === account.id) as box (box.id)}
        <button
          class="box"
          class:current={box.id === mail.mailboxId}
          class:drop={mail.drag?.over === box.id}
          class:nodrop={!!mail.drag && !mail.canDrop(box)}
          data-box={box.id}
          onclick={() => mail.openMailbox(box.id)}
          oncontextmenu={(e) => {
            e.preventDefault()
            mail.folderMenu({ x: e.clientX, y: e.clientY }, box)
          }}
        >
          <span class="icon"><Icon name={box.role ?? 'folder'} /></span>
          <span class="name">{box.name}</span>
          {#if box.junk_like}
            <!-- Unread junk is most of the folder, and none of it is news. Only
                 mail the server moved out of the inbox after its notification
                 went out counts. -->
            {#if box.from_inbox}<span class="count" title={t('在收件箱里待过、后来被服务器挪到这里的未读邮件')}>{box.from_inbox}</span>{/if}
          {:else if box.unread && box.role !== 'trash' && box.role !== 'sent' && box.role !== 'drafts' && box.role !== 'all'}
            <span class="count">{box.unread}</span>
          {/if}
        </button>
      {/each}
    {/if}
  {/each}
  {#if mail.outbox.length}
    <button class="box outbox" onclick={() => mail.openOutbox()} title={t('等着发的和没发出去的邮件（g o）')}>
      <span class="icon"><Icon name="outbox" /></span>
      <span class="name">{t('发件箱')}</span>
      <span class="count" class:bad={mail.outbox.some((r) => r.state === 'failed')}>{mail.outbox.length}</span>
    </button>
  {/if}
  <div class="foot">
    <button onclick={() => mail.run('palette.open')} title={t('全部命令，可以搜')}><kbd>{mail.keyOf('palette.open')}</kbd> {t('命令')}</button>
    <button onclick={() => mail.run('help.keys')} title={t('键位一览')}><kbd>{mail.keyOf('help.keys')}</kbd> {t('键位')}</button>
    <button class="gear" aria-label={t('设置')} title={t('设置、账号、同步、更新……')} onclick={(e) => mail.appMenu(e.currentTarget)}>
      <Icon name="settings" size={15} />
    </button>
  </div>
</nav>

<style>
  .side {
    background: var(--bg-side);
    border-right: 1px solid var(--line);
    overflow-y: auto;
    padding: 10px 6px;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }
  .compose {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 0 0 10px;
    padding: 6px 8px;
    border: 1px solid var(--line);
    border-radius: 6px;
    background: var(--bg);
    color: var(--fg);
    font: inherit;
    font-weight: 600;
    text-align: left;
    cursor: pointer;
  }
  .compose :global(svg) {
    width: 18px;
    color: var(--accent);
  }
  .compose span {
    flex: 1;
  }
  .compose:hover {
    border-color: var(--accent);
  }
  .acct {
    display: flex;
    align-items: center;
    border-radius: 6px;
  }
  .acct:hover {
    background: var(--bg-hover);
  }
  .more {
    flex: none;
    display: flex;
    padding: 4px 6px;
    border: 0;
    border-radius: 6px;
    background: none;
    color: var(--fg-dim);
    cursor: pointer;
    visibility: hidden;
  }
  .more:hover {
    color: var(--fg);
  }
  .pointing .acct:hover .more,
  .more:focus-visible {
    visibility: visible;
  }
  .account {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: baseline;
    gap: 6px;
    padding: 4px 8px 6px;
    border: 0;
    border-radius: 6px;
    background: none;
    font: inherit;
    font-size: 12px;
    color: var(--fg-dim);
    text-align: left;
    cursor: pointer;
  }
  /* A collapsed account below the open account's folders. */
  .box + .acct {
    margin-top: 8px;
  }
  .dot {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    align-self: center;
  }
  /* The same mark as on the rows of a multi-account list. */
  .dot.bar {
    width: 4px;
    height: 14px;
    margin: 0 2px;
    border-radius: 2px;
  }
  .together {
    display: flex;
    flex-direction: column;
    gap: 1px;
    margin-bottom: 8px;
  }
  .email {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    flex: 1;
  }
  .state {
    flex: none;
  }
  .state.bad {
    color: var(--danger);
  }
  .fix {
    margin: 0 8px 6px;
    padding: 4px 8px;
    border: 1px solid var(--danger);
    color: var(--danger);
    background: none;
    border-radius: 6px;
    font: inherit;
    font-size: 12px;
    cursor: pointer;
  }
  .box {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 5px 8px;
    border: 0;
    border-radius: 6px;
    background: none;
    color: var(--fg);
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .box:hover {
    background: var(--bg-hover);
  }
  .box.current {
    background: var(--bg-cursor);
    font-weight: 600;
  }
  /* Dragged mail: where it can go, and where it is about to be dropped. */
  .box.nodrop {
    opacity: 0.45;
  }
  .box.drop {
    background: var(--accent);
    color: var(--bg);
  }
  .box.drop .icon,
  .box.drop .count {
    color: inherit;
  }
  .icon {
    width: 18px;
    display: flex;
    justify-content: center;
    color: var(--fg-dim);
  }
  .side.active .box.current {
    box-shadow: inset 3px 0 0 var(--accent);
  }
  .box.current .icon {
    color: var(--accent);
  }
  .name {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .count {
    font-size: 12px;
    color: var(--accent);
    font-variant-numeric: tabular-nums;
  }
  .outbox {
    margin-top: 8px;
  }
  .count.bad {
    color: var(--danger);
  }
  .foot {
    margin-top: auto;
    display: flex;
    align-items: center;
    gap: 2px;
    padding-top: 10px;
  }
  .foot button {
    display: flex;
    align-items: center;
    gap: 5px;
    padding: 3px 6px;
    border: 0;
    border-radius: 6px;
    background: none;
    color: var(--fg-dim);
    font: inherit;
    font-size: 12px;
    white-space: nowrap;
    cursor: pointer;
  }
  .foot button:hover {
    background: var(--bg-hover);
    color: var(--fg);
  }
  .foot .gear {
    margin-left: auto;
    padding: 4px 6px;
  }
</style>
