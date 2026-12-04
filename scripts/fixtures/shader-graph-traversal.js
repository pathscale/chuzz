// Shader node child enumeration from the v143 game bundle, with descriptive local names.
function* children(node, includeSerializable = false) {
  for (let property in node) {
    if (property.startsWith("_")) continue;
    let value = node[property];
    if (Array.isArray(value)) {
      for (let index = 0; index < value.length; index++) {
        let child = value[index];
        if (child && (child.dZ === true || includeSerializable && typeof child.toJSON === "function")) {
          yield { property, index, child };
        }
      }
    } else if (value && value.dZ === true) {
      yield { property, child: value };
    } else if (typeof value === "object") {
      for (let index in value) {
        let child = value[index];
        if (child && (child.dZ === true || includeSerializable && typeof child.toJSON === "function")) {
          yield { property, index, child };
        }
      }
    }
  }
}

function runTraversal() {
  const leaf = { dZ: true };
  const serializable = { toJSON() { return {}; } };
  const graph = Object.create({ inherited: leaf });
  graph._private = leaf;
  graph.direct = leaf;
  graph.array = [leaf, null, leaf, serializable];
  graph.nested = { color: leaf, missing: null };
  graph.empty = null;
  const expected = "direct,array:0,array:2,nested:color,inherited";
  function paths(includeSerializable) {
    const seen = [];
    const it = children(graph, includeSerializable);
    let step;
    while (!(step = it.next()).done) {
      const edge = step.value;
      if (edge.child !== (edge.index === 3 ? serializable : leaf)) throw Error("Incorrect node identity");
      seen.push(edge.property + (edge.index === undefined ? "" : ":" + edge.index));
    }
    return seen.join(",");
  }
  if (paths(false) !== expected || paths(true) !== expected.replace("array:2", "array:2,array:3")) {
    throw Error("Incorrect shader graph traversal order or filtering");
  }
  let count = 0;
  for (let n = 0; n < 300; n++) {
    const it = children(graph);
    while (!it.next().done) count++;
  }
  if (count !== 1500) throw Error("Incorrect traversal count " + count);
  return count;
}
