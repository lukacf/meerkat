function invoke(args) {
  if (Object.keys(args).length !== 1 || args.channel !== "#launch") return null;
  return { channel: "#launch", messages: ["12", "18", "24"].map(text => ({ text })) };
}
