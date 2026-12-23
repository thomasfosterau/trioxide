// No imports or exports, but still an ES module: the package.json above says so. Lowering
// `using` must import its helper, not `require` it.
{
  using resource = {
    [Symbol.dispose]() {
      console.log("disposed");
    },
  };
  console.log("using", typeof resource);
}
