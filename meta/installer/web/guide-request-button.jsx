import React, { createContext, useContext, useId } from "react";

// Only pass the disclosure down to the plan, inspector and build controls.
// The composer owns the files and the actual request.
export const GuideFileNotice = createContext(null);

export function guideFileNotice(count, needsConnection) {
  if (!count) return null;
  if (needsConnection) return "Opens Guide settings without sending files to the guide.";
  const files = count === 1 ? "your attached file" : `${count} attached files`;
  return `Sends this request and ${files} to the guide. Your draft stays here.`;
}

export function GuideRequestButton({ children, ...props }) {
  const notice = useContext(GuideFileNotice);
  const id = useId();
  return <>
    <button type="button" {...props} aria-describedby={notice ? id : undefined}>{children}</button>
    {notice && <small id={id} className="setup-guide-file-notice">{notice}</small>}
  </>;
}
