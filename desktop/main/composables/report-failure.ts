// Every failure the user would notice goes through here: logged, and shown
// in a dialog. Errors that only reach the console look, from the user's side,
// like a button that does nothing.

// Titles + messages with a dialog currently open, so one failure repeating
// (a retry loop, several components hitting the same dead server) shows once.
const open = new Set<string>();

export function errorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === "string") return error;
  try {
    return JSON.stringify(error);
  } catch {
    return String(error);
  }
}

export function reportFailure(title: string, error: unknown) {
  console.error(title, error);

  const description = errorMessage(error);
  const key = `${title}\n${description}`;
  if (open.has(key)) return;
  open.add(key);

  createModal(
    ModalType.Notification,
    { title, description, buttonText: "Close" },
    (_, close) => {
      open.delete(key);
      close();
    },
  );
}
