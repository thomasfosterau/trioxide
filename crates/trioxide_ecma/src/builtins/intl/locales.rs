//! The locales Node 22 has data for. Generated from V8.

/// Every locale, with the services that have data of their own for it: `c` for collation,
/// `l` for lists and `p` for plural rules. The other services have data for all of them.
pub(super) const LOCALES: &str = "\
    af:clp af-NA:l af-ZA:l agq agq-CM ak:lp ak-GH:l am:clp am-ET:l ar:clp ar-001:l ar-AE:l \
    ar-BH:l ar-DJ:l ar-DZ:l ar-EG:l ar-EH:l ar-ER:l ar-IL:l ar-IQ:l ar-JO:l ar-KM:l ar-KW:l \
    ar-LB:l ar-LY:l ar-MA:l ar-MR:l ar-OM:l ar-PS:l ar-QA:l ar-SA:cl ar-SD:l ar-SO:l ar-SS:l \
    ar-SY:l ar-TD:l ar-TN:l ar-YE:l ars:p as:clp as-IN:l asa:p asa-TZ ast:lp ast-ES:l az:clp \
    az-AZ:l az-Cyrl:l az-Cyrl-AZ:l az-Latn:l az-Latn-AZ:l ba:l ba-RU:l bas bas-CM be:clp be-BY:l \
    bem:p bem-ZM bez:p bez-TZ bg:clp bg-BG:l bgc bgc-IN bho:p bho-IN blo:clp blo-BJ:l bm:p bm-ML \
    bn:clp bn-BD:l bn-IN:l bo:cp bo-CN bo-IN br:clp br-FR:l brx:lp brx-IN:l bs:clp bs-BA:l \
    bs-Cyrl:cl bs-Cyrl-BA:l bs-Latn:l bs-Latn-BA:l bua bua-RU ca:clp ca-AD:l ca-ES:l ca-FR:l \
    ca-IT:l ccp:l ccp-BD:l ccp-IN:l ce:p ce-RU ceb:clp ceb-PH:l cgg:p cgg-UG chr:clp chr-US:l \
    ckb:p ckb-IQ ckb-IR cs:clp cs-CZ:l csw:lp csw-CA:l cv:lp cv-RU:l cy:clp cy-GB:l da:clp \
    da-DK:l da-GL:l dav dav-KE de:clp de-AT:cl de-BE:l de-CH:l de-DE:l de-IT:l de-LI:l de-LU:l \
    dje dje-NE doi:lp doi-IN:l dsb:clp dsb-DE:l dua dua-CM dyo dyo-SN dz:clp dz-BT:l ebu ebu-KE \
    ee:clp ee-GH:l ee-TG:l el:clp el-CY:l el-GR:l en:clp en-001:l en-150:l en-AE:l en-AG:l \
    en-AI:l en-AS:l en-AT:l en-AU:l en-BB:l en-BE:l en-BI:l en-BM:l en-BS:l en-BW:l en-BZ:l \
    en-CA:l en-CC:l en-CH:l en-CK:l en-CM:l en-CX:l en-CY:l en-CZ:l en-DE:l en-DG:l en-DK:l \
    en-DM:l en-EE:l en-ER:l en-ES:l en-FI:l en-FJ:l en-FK:l en-FM:l en-FR:l en-GB:l en-GD:l \
    en-GE:l en-GG:l en-GH:l en-GI:l en-GM:l en-GS:l en-GU:l en-GY:l en-HK:l en-HU:l en-ID:l \
    en-IE:l en-IL:l en-IM:l en-IN:l en-IO:l en-IT:l en-JE:l en-JM:l en-JP:l en-KE:l en-KI:l \
    en-KN:l en-KY:l en-LC:l en-LR:l en-LS:l en-LT:l en-LV:l en-MG:l en-MH:l en-MO:l en-MP:l \
    en-MS:l en-MT:l en-MU:l en-MV:l en-MW:l en-MY:l en-NA:l en-NF:l en-NG:l en-NL:l en-NO:l \
    en-NR:l en-NU:l en-NZ:l en-PG:l en-PH:l en-PK:l en-PL:l en-PN:l en-PR:l en-PT:l en-PW:l \
    en-RO:l en-RW:l en-SB:l en-SC:l en-SD:l en-SE:l en-SG:l en-SH:l en-SI:l en-SK:l en-SL:l \
    en-SS:l en-SX:l en-SZ:l en-TC:l en-TK:l en-TO:l en-TT:l en-TV:l en-TZ:l en-UA:l en-UG:l \
    en-UM:l en-US:cl en-VC:l en-VG:l en-VI:l en-VU:l en-WS:l en-ZA:l en-ZM:l en-ZW:l eo:clp \
    eo-001:l es:clp es-419:l es-AR:l es-BO:l es-BR:l es-BZ:l es-CL:l es-CO:l es-CR:l es-CU:l \
    es-DO:l es-EA:l es-EC:l es-ES:l es-GQ:l es-GT:l es-HN:l es-IC:l es-MX:l es-NI:l es-PA:l \
    es-PE:l es-PH:l es-PR:l es-PY:l es-SV:l es-US:l es-UY:l es-VE:l et:clp et-EE:l eu:lp eu-ES:l \
    ewo ewo-CM fa:clp fa-AF:cl fa-IR:l ff:clp ff-Adlm:cl ff-Adlm-BF:l ff-Adlm-CM:l ff-Adlm-GH:l \
    ff-Adlm-GM:l ff-Adlm-GN:l ff-Adlm-GW:l ff-Adlm-LR:l ff-Adlm-MR:l ff-Adlm-NE:l ff-Adlm-NG:l \
    ff-Adlm-SL:l ff-Adlm-SN:l ff-BF:l ff-CM:l ff-GH:l ff-GM:l ff-GN:l ff-GW:l ff-LR:l ff-Latn \
    ff-Latn-BF ff-Latn-CM ff-Latn-GH ff-Latn-GM ff-Latn-GN ff-Latn-GW ff-Latn-LR ff-Latn-MR \
    ff-Latn-NE ff-Latn-NG ff-Latn-SL ff-Latn-SN ff-MR:l ff-NE:l ff-NG:l ff-SL:l ff-SN:l fi:clp \
    fi-FI:l fil:clp fil-PH:l fo:clp fo-DK:l fo-FO:l fr:clp fr-BE:l fr-BF:l fr-BI:l fr-BJ:l \
    fr-BL:l fr-CA:cl fr-CD:l fr-CF:l fr-CG:l fr-CH:l fr-CI:l fr-CM:l fr-DJ:l fr-DZ:l fr-FR:l \
    fr-GA:l fr-GF:l fr-GN:l fr-GP:l fr-GQ:l fr-HT:l fr-KM:l fr-LU:l fr-MA:l fr-MC:l fr-MF:l \
    fr-MG:l fr-ML:l fr-MQ:l fr-MR:l fr-MU:l fr-NC:l fr-NE:l fr-PF:l fr-PM:l fr-RE:l fr-RW:l \
    fr-SC:l fr-SN:l fr-SY:l fr-TD:l fr-TG:l fr-TN:l fr-VU:l fr-WF:l fr-YT:l fur:lp fur-IT:l \
    fy:clp fy-NL:l ga:clp ga-GB:l ga-IE:l gaa:l gaa-GH:l gd:lp gd-GB:l gl:clp gl-ES:l gsw:lp \
    gsw-CH:l gsw-FR:l gsw-LI:l gu:clp gu-IN:l guz guz-KE gv:p gv-IM ha:clp ha-GH:l ha-NE:l \
    ha-NG:l haw:cp haw-US he:clp he-IL:cl hi:clp hi-IN:l hi-Latn:l hi-Latn-IN:l hr:clp hr-BA:l \
    hr-HR:l hsb:clp hsb-DE:l hu:clp hu-HU:l hy:clp hy-AM:l ia:lp ia-001:l id:clp id-ID:cl ie:lp \
    ie-EE:l ig:clp ig-NG:l ii:lp ii-CN:l is:clp is-IS:l it:clp it-CH:l it-IT:l it-SM:l it-VA:l \
    ja:clp ja-JP:l jgo:lp jgo-CM:l jmc:p jmc-TZ jv:lp jv-ID:l ka:clp ka-GE:l kab:p kab-DZ kam \
    kam-KE kde:p kde-TZ kea:lp kea-CV:l kgp:l kgp-BR:l khq khq-ML ki ki-KE kk:clp kk-Arab:cl \
    kk-Arab-CN:l kk-CN:l kk-Cyrl:l kk-Cyrl-KZ:l kk-KZ:l kkj:p kkj-CM kl:cp kl-GL kln kln-KE \
    km:clp km-KH:l kn:clp kn-IN:l ko:clp ko-CN:l ko-KP:l ko-KR:l kok:clp kok-Deva:l \
    kok-Deva-IN:l kok-IN:l kok-Latn:lp kok-Latn-IN:l ks:lp ks-Arab:l ks-Arab-IN:l ks-Deva:l \
    ks-Deva-IN:l ks-IN:l ksb:p ksb-TZ ksf ksf-CM ksh:lp ksh-DE:l ku:clp ku-IQ:l ku-Latn:l \
    ku-Latn-IQ:l ku-Latn-SY:l ku-Latn-TR:l ku-SY:l ku-TR:l kw:p kw-GB kxv:l kxv-Deva:l \
    kxv-Deva-IN:l kxv-IN:l kxv-Latn:l kxv-Latn-IN:l kxv-Orya:l kxv-Orya-IN:l kxv-Telu:l \
    kxv-Telu-IN:l ky:clp ky-KG:l lb:clp lb-LU:l lg:p lg-UG lij:cp lij-IT lmo lmo-IT ln:cp ln-AO \
    ln-CD ln-CF ln-CG lo:clp lo-LA:l lrc lrc-IQ lrc-IR lt:clp lt-LT:l lu lu-CD luo luo-KE luy \
    luy-KE lv:clp lv-LV:l mai:l mai-IN:l mas:p mas-KE mas-TZ mer mer-KE mfe mfe-MU mg:p mg-MG \
    mgh mgh-MZ mi:l mi-NZ:l mk:clp mk-MK:l ml:clp ml-IN:l mn:clp mn-MN:l mni:l mni-Beng:l \
    mni-Beng-IN:l mni-IN:l mr:clp mr-IN:l ms:clp ms-BN:l ms-ID:l ms-MY:l ms-SG:l mt:clp mt-MT:l \
    mua mua-CM my:clp my-MM:l mzn mzn-IR naq:p naq-NA nb:clp nd:p nd-ZW nds nds-DE nds-NL ne:clp \
    ne-IN:l ne-NP:l nl:clp nl-AW:l nl-BE:l nl-BQ:l nl-CW:l nl-NL:l nl-SR:l nl-SX:l nmg nmg-CM \
    nn:clp nn-NO:l nnh:p nnh-CM no:clp no-NO:l nqo:p nqo-GN nso:cp nso-ZA nus nus-SS nyn:p \
    nyn-UG oc oc-ES oc-FR om:cp om-ET om-KE or:clp or-IN:l os:lp os-GE:l os-RU:l pa:clp \
    pa-Arab:l pa-Arab-PK:l pa-Guru:cl pa-Guru-IN:cl pa-IN:cl pa-PK:l pcm:lp pcm-NG:l pl:clp \
    pl-PL:l pms pms-IT prg:p prg-PL ps:clp ps-AF:l ps-PK:l pt:clp pt-AO:l pt-BR:l pt-CH:l \
    pt-CV:l pt-GQ:l pt-GW:l pt-LU:l pt-MO:l pt-MZ:l pt-PT:lp pt-ST:l pt-TL:l qu:l qu-BO:l \
    qu-EC:l qu-PE:l raj raj-IN rm:lp rm-CH:l rn rn-BI ro:clp ro-MD:l ro-RO:l rof:p rof-TZ ru:clp \
    ru-BY:l ru-KG:l ru-KZ:l ru-MD:l ru-RU:l ru-UA:l rw rw-RW rwk:p rwk-TZ sa:cl sa-IN:l sah:lp \
    sah-RU:l saq:p saq-KE sat:p sat-IN sat-Olck sat-Olck-IN sbp sbp-TZ sc:lp sc-IT:l scn:lp \
    scn-IT:l sd:lp sd-Arab:l sd-Arab-PK:l sd-Deva:l sd-Deva-IN:l sd-IN:l sd-PK:l se:clp se-FI:l \
    se-NO:l se-SE:l seh:p seh-MZ ses:p ses-ML sg:p sg-CF shi:p shi-Latn shi-Latn-MA shi-MA \
    shi-Tfng shi-Tfng-MA shn:l shn-MM:l shn-TH:l si:clp si-LK:l sk:clp sk-SK:l sl:clp sl-SI:l \
    smn:cp smn-FI sn:p sn-ZW so:lp so-DJ:l so-ET:l so-KE:l so-SO:l sq:clp sq-AL:l sq-MK:l \
    sq-XK:l sr:clp sr-BA:cl sr-Cyrl:cl sr-Cyrl-BA:cl sr-Cyrl-ME:cl sr-Cyrl-RS:cl sr-Cyrl-XK:l \
    sr-Latn:cl sr-Latn-BA:cl sr-Latn-ME:l sr-Latn-RS:cl sr-Latn-XK:l sr-ME:cl sr-RS:cl sr-XK:l \
    st:cp st-LS st-ZA su:lp su-ID:l su-Latn:l su-Latn-ID:l sv:clp sv-AX:l sv-FI:l sv-SE:l sw:clp \
    sw-CD:l sw-KE:l sw-TZ:l sw-UG:l syr:lp syr-IQ:l syr-SY:l szl szl-PL ta:clp ta-IN:l ta-LK:l \
    ta-MY:l ta-SG:l te:clp te-IN:l teo:p teo-KE teo-UG tg:l tg-TJ:l th:clp th-TH:l ti:lp ti-ER:l \
    ti-ET:l tk:clp tk-TM:l tn:cp tn-BW tn-ZA to:clp to-TO:l tok tok-001 tr:clp tr-CY:l tr-TR:l \
    tt:l tt-RU:l twq twq-NE tyv tyv-RU tzm:p tzm-MA ug:clp ug-CN:l uk:clp uk-UA:l ur:clp ur-IN:l \
    ur-PK:l uz:clp uz-AF:l uz-Arab:l uz-Arab-AF:l uz-Cyrl:l uz-Cyrl-UZ:l uz-Latn:l uz-Latn-UZ:l \
    uz-UZ:l vai vai-LR vai-Latn vai-Latn-LR vai-Vaii vai-Vaii-LR vec:lp vec-IT:l vi:clp vi-VN:l \
    vmw vmw-MZ vun:p vun-TZ wae:clp wae-CH:l wo:clp wo-SN:l xh:clp xh-ZA:l xnr:l xnr-IN:l xog:p \
    xog-UG yav yav-CM yi:clp yi-UA:l yo:clp yo-BJ:l yo-NG:l yrl:l yrl-BR:l yrl-CO:l yrl-VE:l \
    yue:lp yue-CN:l yue-HK:l yue-Hans:l yue-Hans-CN:l yue-Hant:l yue-Hant-CN:l yue-Hant-HK:l \
    yue-Hant-MO:l yue-MO:l zgh zgh-MA zh:clp zh-CN:cl zh-HK:cl zh-Hans:cl zh-Hans-CN:cl \
    zh-Hans-HK:l zh-Hans-MO:l zh-Hans-MY:l zh-Hans-SG:cl zh-Hant:cl zh-Hant-HK:cl zh-Hant-MO:cl \
    zh-Hant-MY:l zh-Hant-TW:cl zh-MO:cl zh-MY:l zh-SG:cl zh-TW:cl zu:clp zu-ZA:l";

/// The collations of a locale besides its default one, `emoji` and `eor`.
pub(super) const COLLATIONS: [(&str, &[&str]); 27] = [
    ("ar", &["compat"]),
    ("ar-SA", &["compat"]),
    ("bn", &["trad"]),
    ("es", &["trad"]),
    ("fi", &["trad"]),
    ("kn", &["trad"]),
    ("sv", &["trad"]),
    ("vi", &["trad"]),
    ("de", &["phonebk"]),
    ("de-AT", &["phonebk"]),
    ("ja", &["unihan"]),
    ("ko", &["searchjl", "unihan"]),
    ("ln", &["phonetic"]),
    ("si", &["dict"]),
    ("zh", &["stroke", "unihan", "zhuyin"]),
    ("zh-CN", &["stroke", "unihan", "zhuyin"]),
    ("zh-Hans", &["stroke", "unihan", "zhuyin"]),
    ("zh-Hans-CN", &["stroke", "unihan", "zhuyin"]),
    ("zh-Hans-SG", &["stroke", "unihan", "zhuyin"]),
    ("zh-SG", &["stroke", "unihan", "zhuyin"]),
    ("zh-HK", &["pinyin", "unihan", "zhuyin"]),
    ("zh-Hant", &["pinyin", "unihan", "zhuyin"]),
    ("zh-Hant-HK", &["pinyin", "unihan", "zhuyin"]),
    ("zh-Hant-MO", &["pinyin", "unihan", "zhuyin"]),
    ("zh-Hant-TW", &["pinyin", "unihan", "zhuyin"]),
    ("zh-MO", &["pinyin", "unihan", "zhuyin"]),
    ("zh-TW", &["pinyin", "unihan", "zhuyin"]),
];
