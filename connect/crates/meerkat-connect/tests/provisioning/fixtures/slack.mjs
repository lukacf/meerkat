function invoke(args) {
  if (Object.keys(args).length !== 1 || args.channel !== "#launch") return null;
  return { channel: "#launch", messages: messages.map(text => ({ text })) };
}
