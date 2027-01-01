"use strict";

const when = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

/** Lists the chats of a project, where they can also be renamed, archived and deleted. */
function chooseChat(vscode, connection, cwd, openId) {
  const { archive: canArchive, delete: canDelete, title: canRename } = connection.can;
  const button = (icon, tooltip) => ({ iconPath: new vscode.ThemeIcon(icon), tooltip });
  const rename = button("edit", "Rename");
  const archive = button("archive", "Archive");
  const restore = button("discard", "Bring back");
  const remove = button("trash", "Delete");
  const showArchived = button("archive", "Archived chats");
  const showUsual = button("arrow-left", "Back");
  const list = vscode.window.createQuickPick();
  list.matchOnDescription = true;
  // A question closes the list otherwise.
  list.ignoreFocusOut = true;
  let isArchive = false;
  const show = async () => {
    const archived = isArchive ? "only" : "exclude";
    const { sessions } = await connection.request("session/list", { cwd, archived });
    list.items = sessions.map(({ sessionId, title, updatedAt }) => {
      const isOpen = sessionId === openId;
      return {
        label: title || "Without a name",
        description: `${when.format(new Date(updatedAt))}${isOpen ? ", open now" : ""}`,
        sessionId,
        // An older Kestrel can do none of this, and the open one is in use.
        buttons: [
          canRename && rename,
          !isOpen && canArchive && (isArchive ? restore : archive),
          !isOpen && canDelete && remove,
        ].filter(Boolean),
      };
    });
    list.buttons = canArchive ? [isArchive ? showUsual : showArchived] : [];
    const none = isArchive ? "No archived chats in this project" : "No earlier chats in this project";
    list.placeholder = sessions.length ? "Go on with an earlier chat of this project" : none;
  };
  const act = async (chosen, { label, sessionId }) => {
    if (chosen === rename) {
      const title = await vscode.window.showInputBox({ prompt: "Name of the chat", value: label });
      if (title?.trim()) await connection.request("session/set_title", { sessionId, title });
    } else if (chosen === remove) {
      const question = `Delete “${label}” for good?`;
      const answer = await vscode.window.showWarningMessage(question, { modal: true }, "Delete");
      if (answer === "Delete") await connection.request("session/delete", { sessionId });
    } else {
      await connection.request(chosen === archive ? "session/archive" : "session/unarchive", { sessionId });
    }
    await show();
    list.show();
  };
  return new Promise((resolve, reject) => {
    const fail = (error) => {
      list.dispose();
      reject(error);
    };
    list.onDidTriggerButton(() => {
      isArchive = !isArchive;
      show().catch(fail);
    });
    let isAsking = false;
    list.onDidTriggerItemButton(({ button: chosen, item }) => {
      isAsking = true;
      act(chosen, item).then(() => (isAsking = false), fail);
    });
    list.onDidAccept(() => {
      resolve(list.selectedItems[0]);
      list.dispose();
    });
    list.onDidHide(() => {
      // An input box takes its place for a moment.
      if (isAsking) return;
      resolve(undefined);
      list.dispose();
    });
    show().then(() => list.show(), fail);
  });
}

module.exports = { chooseChat };
