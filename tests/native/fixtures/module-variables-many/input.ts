// More variables of one module than Rust's macros recurse.

let count = 0;
const next = (): any => ({ value: count++ });

let v0 = next(), v1 = next(), v2 = next(), v3 = next(), v4 = next(), v5 = next(), v6 = next(), v7 = next(), v8 = next(), v9 = next();
let v10 = next(), v11 = next(), v12 = next(), v13 = next(), v14 = next(), v15 = next(), v16 = next(), v17 = next(), v18 = next(), v19 = next();
let v20 = next(), v21 = next(), v22 = next(), v23 = next(), v24 = next(), v25 = next(), v26 = next(), v27 = next(), v28 = next(), v29 = next();
let v30 = next(), v31 = next(), v32 = next(), v33 = next(), v34 = next(), v35 = next(), v36 = next(), v37 = next(), v38 = next(), v39 = next();
let v40 = next(), v41 = next(), v42 = next(), v43 = next(), v44 = next(), v45 = next(), v46 = next(), v47 = next(), v48 = next(), v49 = next();
let v50 = next(), v51 = next(), v52 = next(), v53 = next(), v54 = next(), v55 = next(), v56 = next(), v57 = next(), v58 = next(), v59 = next();
let v60 = next(), v61 = next(), v62 = next(), v63 = next(), v64 = next(), v65 = next(), v66 = next(), v67 = next(), v68 = next(), v69 = next();
let v70 = next(), v71 = next(), v72 = next(), v73 = next(), v74 = next(), v75 = next(), v76 = next(), v77 = next(), v78 = next(), v79 = next();
let v80 = next(), v81 = next(), v82 = next(), v83 = next(), v84 = next(), v85 = next(), v86 = next(), v87 = next(), v88 = next(), v89 = next();
let v90 = next(), v91 = next(), v92 = next(), v93 = next(), v94 = next(), v95 = next(), v96 = next(), v97 = next(), v98 = next(), v99 = next();
let v100 = next(), v101 = next(), v102 = next(), v103 = next(), v104 = next(), v105 = next(), v106 = next(), v107 = next(), v108 = next(), v109 = next();
let v110 = next(), v111 = next(), v112 = next(), v113 = next(), v114 = next(), v115 = next(), v116 = next(), v117 = next(), v118 = next(), v119 = next();
let v120 = next(), v121 = next(), v122 = next(), v123 = next(), v124 = next(), v125 = next(), v126 = next(), v127 = next(), v128 = next(), v129 = next();
let v130 = next(), v131 = next(), v132 = next(), v133 = next(), v134 = next(), v135 = next(), v136 = next(), v137 = next(), v138 = next(), v139 = next();

/** Changes some, so that all are kept where functions find them. */
function swap(): void {
  [v0, v1, v2, v3, v4, v5, v6, v7, v8, v9] = [v9, v8, v7, v6, v5, v4, v3, v2, v1, v0];
  [v10, v11, v12, v13, v14, v15, v16, v17, v18, v19] = [v19, v18, v17, v16, v15, v14, v13, v12, v11, v10];
  [v20, v21, v22, v23, v24, v25, v26, v27, v28, v29] = [v29, v28, v27, v26, v25, v24, v23, v22, v21, v20];
  [v30, v31, v32, v33, v34, v35, v36, v37, v38, v39] = [v39, v38, v37, v36, v35, v34, v33, v32, v31, v30];
  [v40, v41, v42, v43, v44, v45, v46, v47, v48, v49] = [v49, v48, v47, v46, v45, v44, v43, v42, v41, v40];
  [v50, v51, v52, v53, v54, v55, v56, v57, v58, v59] = [v59, v58, v57, v56, v55, v54, v53, v52, v51, v50];
  [v60, v61, v62, v63, v64, v65, v66, v67, v68, v69] = [v69, v68, v67, v66, v65, v64, v63, v62, v61, v60];
  [v70, v71, v72, v73, v74, v75, v76, v77, v78, v79] = [v79, v78, v77, v76, v75, v74, v73, v72, v71, v70];
  [v80, v81, v82, v83, v84, v85, v86, v87, v88, v89] = [v89, v88, v87, v86, v85, v84, v83, v82, v81, v80];
  [v90, v91, v92, v93, v94, v95, v96, v97, v98, v99] = [v99, v98, v97, v96, v95, v94, v93, v92, v91, v90];
  [v100, v101, v102, v103, v104, v105, v106, v107, v108, v109] = [v109, v108, v107, v106, v105, v104, v103, v102, v101, v100];
  [v110, v111, v112, v113, v114, v115, v116, v117, v118, v119] = [v119, v118, v117, v116, v115, v114, v113, v112, v111, v110];
  [v120, v121, v122, v123, v124, v125, v126, v127, v128, v129] = [v129, v128, v127, v126, v125, v124, v123, v122, v121, v120];
  [v130, v131, v132, v133, v134, v135, v136, v137, v138, v139] = [v139, v138, v137, v136, v135, v134, v133, v132, v131, v130];
}

export function main(): void {
  swap();
  const all = [
    v0, v1, v2, v3, v4, v5, v6, v7, v8, v9,
    v10, v11, v12, v13, v14, v15, v16, v17, v18, v19,
    v20, v21, v22, v23, v24, v25, v26, v27, v28, v29,
    v30, v31, v32, v33, v34, v35, v36, v37, v38, v39,
    v40, v41, v42, v43, v44, v45, v46, v47, v48, v49,
    v50, v51, v52, v53, v54, v55, v56, v57, v58, v59,
    v60, v61, v62, v63, v64, v65, v66, v67, v68, v69,
    v70, v71, v72, v73, v74, v75, v76, v77, v78, v79,
    v80, v81, v82, v83, v84, v85, v86, v87, v88, v89,
    v90, v91, v92, v93, v94, v95, v96, v97, v98, v99,
    v100, v101, v102, v103, v104, v105, v106, v107, v108, v109,
    v110, v111, v112, v113, v114, v115, v116, v117, v118, v119,
    v120, v121, v122, v123, v124, v125, v126, v127, v128, v129,
    v130, v131, v132, v133, v134, v135, v136, v137, v138, v139,
  ];
  console.log(all.map((it) => it.value).join());
}
