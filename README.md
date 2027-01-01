# CS2 Account Manager

A small Windows app that shows which of your CS2 accounts are ready to play and which are on cooldown.

![The account list, with made-up accounts](docs/screenshot.png)

## What it shows

- **Cooldown:** a live countdown, with the likely reason. Hover for the details.
- **VAC bans in CS2 only.** Bans in other games are ignored. Banned accounts are dimmed at the bottom.
- **Community bans:** marked under the account name.
- **Ranks:** average, top, or one specific map for all accounts. Hover for each map and Wingman.
- **Premier rating**, Steam avatar and alias.
- **Tags** such as "Red Trust", which you can also filter by.

## Download

Get `CS2-accounts.exe` from the [latest release](../../releases/latest) and open it. There is nothing to install. It needs Windows 10 or 11.

Windows may warn about an unknown publisher, because the app isn't signed. To open it anyway, choose **More info**, then **Run anyway**.

## Using it

1. Press **Add account** and log in with your Steam username and password. Steam Guard codes and approving on your phone both work.
2. Press **Check all**, or the round arrow next to one account.
3. Press **Play** to open Steam logged in to that account. If Steam is open, it closes first, but never while a game is running.
4. Press **+** under a name to add, remove or delete tags.

## Good to know

- **Your password is never saved.** The app keeps the login session Steam gives it, encrypted for your Windows user, in `%LOCALAPPDATA%\cs2-accounts`.
- **Play gives that saved login to Steam** if Steam doesn't remember the account itself. If you choose "Log out" in Steam, you may have to add the account here again.
- **A new cooldown shows the account as playing CS2 for a moment.** That is how the app gets the reason, once per cooldown. Other checks don't do this.
- **Reasons are marked "likely"** because Steam only sends a number, and not every number's meaning has been confirmed.
- This is an unofficial tool, not connected to Valve. The rank and map icons, and the default avatar in the picture, are Valve's.
