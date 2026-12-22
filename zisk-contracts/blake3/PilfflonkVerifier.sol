// SPDX-License-Identifier: MIT OR Apache-2.0
pragma solidity >=0.7.0 <0.9.0;

/// @title PilfflonkVerifier
/// @notice Verifies the pilfflonk proofs of one vkey (its DIGEST below): its pilfflonk.vkey.json,
///         from which `proofman-setup setup-pilfflonk --solidity` or
///         `proofman-setup pilfflonk-solidity` generated it.
/// @dev    It accepts exactly the proofs the JS verifier (pilfflonk/js, verify.js) accepts, and its
///         steps are the JS's. Calldata: `proof` is the proof's bytes (the commitments of the
///         non-fixed f_i, W, W', the evaluations, the Q_i(xi) if Q is split, inv and invZh) as
///         big-endian words, followed by the auxiliary inverses 1/(xi - w^j) of the firstRow and
///         lastRow boundaries, if any; `pubSignals`, the publics. Its structure is snarkjs
///         0.7.6's fflonk verifier (verifier_fflonk.sol.ejs), on the precompiles 0x06, 0x07 and
///         0x08 on BN254; on BLS12-381, EIP-2537's G1MSM (0x0c) and pairing (0x0f), with the
///         opening's points summed in one MSM.
// The static part of the contract: setup/pilfflonk/src/solidity.rs replaces each marker line, the
// tag "generated" and a part's name, with the curve's and the vkey's constants, the curve's Yul
// (sol/bn254.yul, sol/bls12_381.yul) or the straight-line Yul of the vkey's layout and qVerifier.
contract PilfflonkVerifier {
    // Scalar field size
    uint256 constant q    = 52435875175126190479447740508185965837690552500527637822603658699938581184513;
    // The bytes of a coordinate of a point in the calldata
    uint256 constant fqBytes = 48;
    // The points as the precompiles take them: EIP-2537's, an Fp element as 64 bytes, the
    // words hi (its top 16 bytes) and lo, and an Fp2 element as c0 then c1
    // [1]_1
    uint256 constant G1_0 = 0x17f1d3a73197d7942695638c4fa9ac0f;
    uint256 constant G1_1 = 0xc3688c4f9774b905a14e3a3f171bac586c55e83ff97a1aeffb3af00adb22c6bb;
    uint256 constant G1_2 = 0x8b3f481e3aaa0f1a09e30ed741d8ae4;
    uint256 constant G1_3 = 0xfcf5e095d5d00af600db18cb2c04b3edd03cc744a2888ae40caa232946c5e7e1;
    // [1]_2
    uint256 constant G2_0 = 0x24aa2b2f08f0a91260805272dc51051;
    uint256 constant G2_1 = 0xc6e47ad4fa403b02b4510b647ae3d1770bac0326a805bbefd48056c8c121bdb8;
    uint256 constant G2_2 = 0x13e02b6052719f607dacd3a088274f65;
    uint256 constant G2_3 = 0x596bd0d09920b61ab5da61bbdc7f5049334cf11213945d57e5ac7d055d042b7e;
    uint256 constant G2_4 = 0xce5d527727d6e118cc9cdc6da2e351a;
    uint256 constant G2_5 = 0xadfd9baa8cbdd3a76d429a695160d12c923ac9cc3baca289e193548608b82801;
    uint256 constant G2_6 = 0x606c4a02ea734cc32acd2b02bc28b99;
    uint256 constant G2_7 = 0xcb3e287e85a763af267492ab572e99ab3f370d275cec1da1aaa9075ff05f79be;

    // The vkey with digest 0x8616489f6d22e07b0955404ecb536a71140a484bed8f510e2c29555b86554b44: `proof` is 230 words
    uint32 constant n = 524288; // Domain size, N = 2^19
    uint256 constant powerW = 20064; // xi = xiSeed^powerW

    // -[x]_2, the vkey's X_2 negated: the pairing checks e(P, [1]_2)·e([W'], -[x]_2) = 1
    uint256 constant NX2_0 = 0x18a33f4f563b9f02d5463c5a9b858fb6;
    uint256 constant NX2_1 = 0xb00ed99cc22e55711108ec8d2364f7e013bd08d75c2a8bdd3ee4556186341836;
    uint256 constant NX2_2 = 0x12e16fae92bb7c5caf26a253db0078be;
    uint256 constant NX2_3 = 0x351626eb33633a1e188c50611163bb310e669c21c0f44abc0b60a920db7e518;
    uint256 constant NX2_4 = 0x2a8a4956a9928d803fd92f6c0234e21;
    uint256 constant NX2_5 = 0xd575b68ba50edb947f9c8b9bf59cbd426241a0c2a8e7beb985fb536063b7e3db;
    uint256 constant NX2_6 = 0xa5d73df9055ee8609d9a888a8c7411a;
    uint256 constant NX2_7 = 0x225294cfb92bf718c08eebc10bdbaca4ea00ad4a50a2583419cf799625847bf;

    // The vkey's digest mod r, the first value of the transcript
    uint256 constant DIGEST = 8213418394318506322417188025454052657637153211371442617691540528305121086275;

    // The commitments of the fixed f_i, the vkey's: never the proof's
    uint256 constant f0_0 = 0x12b431233f11cf273c76ddf027ff0417;
    uint256 constant f0_1 = 0x1594a65ed3de59b13fb7ec54e8f4bc4ac677b641086ecd996bfc76cb9ec0b4d4;
    uint256 constant f0_2 = 0x188326f7e4543842023833f6b1da5f0d;
    uint256 constant f0_3 = 0xb18628eaf385cb3330ceb8bf551e7e35fd44bf2d91e42aa95a52c5bb0ea3ed2f;
    uint256 constant f1_0 = 0x2c5e3b81a8213cfbc2d775f3edd9863;
    uint256 constant f1_1 = 0x75a2ab95189264b3273ef5ee28c03de8fa5c95b7a2703af0770559f712710a3e;
    uint256 constant f1_2 = 0x3c417426d5f47ac9ecb22750fc392fb;
    uint256 constant f1_3 = 0x551d22950f7bdc21ea1f5427a34c224ed1fdfdc5c8201911ad22b0ae0c7fae36;
    uint256 constant f2_0 = 0x102c85d1d33f996a8e04f94e22a1ca95;
    uint256 constant f2_1 = 0xde19e5793ac4515af04085073bfd32120f9e95b6178d57d7caedcdba1257cc93;
    uint256 constant f2_2 = 0x17932cca45483c35c37759c67541bc32;
    uint256 constant f2_3 = 0xdc171d14bc0d31ee55adc6f11f349005bfd4f10af6f1afbbaa6da63c5b0b9d2d;

    // Proof calldata: the byte offset of every value (proof.rs, Proof::to_bytes)
    uint256 constant pF3 = 4; // [f3]_1, stage 1
    uint256 constant pF4 = 100; // [f4]_1, stage 1
    uint256 constant pF5 = 196; // [f5]_1, stage 1
    uint256 constant pF6 = 292; // [f6]_1, stage 1
    uint256 constant pF7 = 388; // [f7]_1, stage 2
    uint256 constant pF8 = 484; // [f8]_1, stage 2
    uint256 constant pF9 = 580; // [f9]_1, stage 2
    uint256 constant pF10 = 676; // [f10]_1, stage 3
    uint256 constant pW = 772; // [W]_1
    uint256 constant pWp = 868; // [W']_1
    uint256 constant pEval2 = 964; // Wrap.S[0] (evMap[2])
    uint256 constant pEval3 = 996; // Wrap.S[1] (evMap[3])
    uint256 constant pEval4 = 1028; // Wrap.S[2] (evMap[4])
    uint256 constant pEval5 = 1060; // Wrap.S[3] (evMap[5])
    uint256 constant pEval6 = 1092; // Wrap.S[4] (evMap[6])
    uint256 constant pEval7 = 1124; // Wrap.S[5] (evMap[7])
    uint256 constant pEval8 = 1156; // Wrap.S[6] (evMap[8])
    uint256 constant pEval9 = 1188; // Wrap.S[7] (evMap[9])
    uint256 constant pEval10 = 1220; // Wrap.S[8] (evMap[10])
    uint256 constant pEval11 = 1252; // Wrap.S[9] (evMap[11])
    uint256 constant pEval12 = 1284; // Wrap.S[10] (evMap[12])
    uint256 constant pEval13 = 1316; // Wrap.S[11] (evMap[13])
    uint256 constant pEval14 = 1348; // Wrap.S[12] (evMap[14])
    uint256 constant pEval15 = 1380; // Wrap.S[13] (evMap[15])
    uint256 constant pEval16 = 1412; // Wrap.S[14] (evMap[16])
    uint256 constant pEval17 = 1444; // Wrap.S[15] (evMap[17])
    uint256 constant pEval18 = 1476; // Wrap.S[16] (evMap[18])
    uint256 constant pEval19 = 1508; // Wrap.S[17] (evMap[19])
    uint256 constant pEval20 = 1540; // Wrap.C[0] (evMap[20])
    uint256 constant pEval21 = 1572; // Wrap.C[1] (evMap[21])
    uint256 constant pEval22 = 1604; // Wrap.C[2] (evMap[22])
    uint256 constant pEval23 = 1636; // Wrap.C[3] (evMap[23])
    uint256 constant pEval24 = 1668; // Wrap.C[4] (evMap[24])
    uint256 constant pEval25 = 1700; // Wrap.PLONK (evMap[25])
    uint256 constant pEval26 = 1732; // Wrap.RANGE_CHECK (evMap[26])
    uint256 constant pEval27 = 1764; // Wrap.G[0] (evMap[27])
    uint256 constant pEval28 = 1796; // Wrap.G[1] (evMap[28])
    uint256 constant pEval29 = 1828; // Wrap.G[2] (evMap[29])
    uint256 constant pEval30 = 1860; // Wrap.G[3] (evMap[30])
    uint256 constant pEval31 = 1892; // Wrap.G[4] (evMap[31])
    uint256 constant pEval32 = 1924; // Wrap.G[5] (evMap[32])
    uint256 constant pEval33 = 1956; // Wrap.G[6] (evMap[33])
    uint256 constant pEval34 = 1988; // Wrap.G[7] (evMap[34])
    uint256 constant pEval35 = 2020; // Wrap.HOLD (evMap[35])
    uint256 constant pEval36 = 2052; // Wrap.INIT_NODE (evMap[36])
    uint256 constant pEval37 = 2084; // Wrap.INIT_CHUNK (evMap[37])
    uint256 constant pEval38 = 2116; // Wrap.INIT_PARENT (evMap[38])
    uint256 constant pEval39 = 2148; // Wrap.IN_NODE (evMap[39])
    uint256 constant pEval40 = 2180; // Wrap.IN_CHUNK (evMap[40])
    uint256 constant pEval41 = 2212; // Wrap.IN_PARENT (evMap[41])
    uint256 constant pEval42 = 2244; // Wrap.BLOCKLEN_ROW (evMap[42])
    uint256 constant pEval43 = 2276; // Wrap.FLAGS (evMap[43])
    uint256 constant pEval44 = 2308; // Wrap.MSG_KEY_X (evMap[44])
    uint256 constant pEval45 = 2340; // Wrap.MSG_KEY_Y (evMap[45])
    uint256 constant pEval46 = 2372; // Wrap.MSG_MUL (evMap[46])
    uint256 constant pEval47 = 2404; // Wrap.FF[0] (evMap[47])
    uint256 constant pEval48 = 2436; // Wrap.FF[1] (evMap[48])
    uint256 constant pEval49 = 2468; // Wrap.FF[2] (evMap[49])
    uint256 constant pEval50 = 2500; // Wrap.FF[3] (evMap[50])
    uint256 constant pEval51 = 2532; // Wrap.FF[4] (evMap[51])
    uint256 constant pEval52 = 2564; // Wrap.FF[5] (evMap[52])
    uint256 constant pEval53 = 2596; // Wrap.FF[6] (evMap[53])
    uint256 constant pEval54 = 2628; // Wrap.FF[7] (evMap[54])
    uint256 constant pEval55 = 2660; // Wrap.FF_NODE (evMap[55])
    uint256 constant pEval56 = 2692; // Wrap.FF_CV (evMap[56])
    uint256 constant pEval57 = 2724; // Wrap.FF_IV[0] (evMap[57])
    uint256 constant pEval58 = 2756; // Wrap.FF_IV[1] (evMap[58])
    uint256 constant pEval59 = 2788; // Wrap.A (evMap[59])
    uint256 constant pEval60 = 2820; // Wrap.B (evMap[60])
    uint256 constant pEval61 = 2852; // Wrap.ROTATION (evMap[61])
    uint256 constant pEval62 = 2884; // Wrap.C_ROT[0] (evMap[62])
    uint256 constant pEval63 = 2916; // Wrap.C_ROT[1] (evMap[63])
    uint256 constant pEval64 = 2948; // Wrap.PUBLICS_ROW[0] (evMap[64])
    uint256 constant pEval65 = 2980; // Wrap.ID (evMap[65])
    uint256 constant pEval66 = 3012; // __L1__ (evMap[66])
    uint256 constant pEval181 = 3044; // __L1__w (evMap[181])
    uint256 constant pEval0 = 3076; // gsumw-1 (evMap[0])
    uint256 constant pEval1 = 3108; // gprodw-1 (evMap[1])
    uint256 constant pEval67 = 3140; // a[0] (evMap[67])
    uint256 constant pEval68 = 3172; // a[1] (evMap[68])
    uint256 constant pEval69 = 3204; // a[2] (evMap[69])
    uint256 constant pEval70 = 3236; // a[3] (evMap[70])
    uint256 constant pEval71 = 3268; // a[4] (evMap[71])
    uint256 constant pEval72 = 3300; // a[5] (evMap[72])
    uint256 constant pEval73 = 3332; // a[6] (evMap[73])
    uint256 constant pEval74 = 3364; // a[7] (evMap[74])
    uint256 constant pEval75 = 3396; // a[8] (evMap[75])
    uint256 constant pEval76 = 3428; // a[9] (evMap[76])
    uint256 constant pEval77 = 3460; // a[10] (evMap[77])
    uint256 constant pEval78 = 3492; // a[11] (evMap[78])
    uint256 constant pEval79 = 3524; // a[12] (evMap[79])
    uint256 constant pEval80 = 3556; // a[13] (evMap[80])
    uint256 constant pEval81 = 3588; // a[14] (evMap[81])
    uint256 constant pEval82 = 3620; // a[15] (evMap[82])
    uint256 constant pEval83 = 3652; // a[16] (evMap[83])
    uint256 constant pEval84 = 3684; // a[17] (evMap[84])
    uint256 constant pEval85 = 3716; // st[0] (evMap[85])
    uint256 constant pEval86 = 3748; // st[1] (evMap[86])
    uint256 constant pEval87 = 3780; // st[2] (evMap[87])
    uint256 constant pEval88 = 3812; // st[3] (evMap[88])
    uint256 constant pEval89 = 3844; // st[4] (evMap[89])
    uint256 constant pEval90 = 3876; // st[5] (evMap[90])
    uint256 constant pEval91 = 3908; // st[6] (evMap[91])
    uint256 constant pEval92 = 3940; // st[7] (evMap[92])
    uint256 constant pEval93 = 3972; // st[8] (evMap[93])
    uint256 constant pEval94 = 4004; // st[9] (evMap[94])
    uint256 constant pEval95 = 4036; // st[10] (evMap[95])
    uint256 constant pEval96 = 4068; // st[11] (evMap[96])
    uint256 constant pEval97 = 4100; // st[12] (evMap[97])
    uint256 constant pEval98 = 4132; // st[13] (evMap[98])
    uint256 constant pEval99 = 4164; // st[14] (evMap[99])
    uint256 constant pEval100 = 4196; // st[15] (evMap[100])
    uint256 constant pEval101 = 4228; // va[0] (evMap[101])
    uint256 constant pEval102 = 4260; // va[1] (evMap[102])
    uint256 constant pEval103 = 4292; // vc (evMap[103])
    uint256 constant pEval104 = 4324; // vb[0] (evMap[104])
    uint256 constant pEval105 = 4356; // vb[1] (evMap[105])
    uint256 constant pEval106 = 4388; // vb[2] (evMap[106])
    uint256 constant pEval107 = 4420; // vb[3] (evMap[107])
    uint256 constant pEval108 = 4452; // vd[0] (evMap[108])
    uint256 constant pEval109 = 4484; // vd[1] (evMap[109])
    uint256 constant pEval110 = 4516; // vd[2] (evMap[110])
    uint256 constant pEval111 = 4548; // vd[3] (evMap[111])
    uint256 constant pEval112 = 4580; // x[0] (evMap[112])
    uint256 constant pEval113 = 4612; // x[1] (evMap[113])
    uint256 constant pEval114 = 4644; // y[0] (evMap[114])
    uint256 constant pEval115 = 4676; // y[1] (evMap[115])
    uint256 constant pEval116 = 4708; // va_p[0] (evMap[116])
    uint256 constant pEval117 = 4740; // va_p[1] (evMap[117])
    uint256 constant pEval118 = 4772; // va_p[2] (evMap[118])
    uint256 constant pEval119 = 4804; // va_p[3] (evMap[119])
    uint256 constant pEval120 = 4836; // vd_p[0] (evMap[120])
    uint256 constant pEval121 = 4868; // vd_p[1] (evMap[121])
    uint256 constant pEval122 = 4900; // vd_p[2] (evMap[122])
    uint256 constant pEval123 = 4932; // vd_p[3] (evMap[123])
    uint256 constant pEval124 = 4964; // vc_p[0] (evMap[124])
    uint256 constant pEval125 = 4996; // vc_p[1] (evMap[125])
    uint256 constant pEval126 = 5028; // vc_p[2] (evMap[126])
    uint256 constant pEval127 = 5060; // vc_p[3] (evMap[127])
    uint256 constant pEval128 = 5092; // vb_p_s[0][0] (evMap[128])
    uint256 constant pEval129 = 5124; // vb_p_s[0][1] (evMap[129])
    uint256 constant pEval130 = 5156; // vb_p_s[1][0] (evMap[130])
    uint256 constant pEval131 = 5188; // vb_p_s[1][1] (evMap[131])
    uint256 constant pEval132 = 5220; // vb_p_s[2][0] (evMap[132])
    uint256 constant pEval133 = 5252; // vb_p_s[2][1] (evMap[133])
    uint256 constant pEval134 = 5284; // vb_p_s[3][0] (evMap[134])
    uint256 constant pEval135 = 5316; // vb_p_s[3][1] (evMap[135])
    uint256 constant pEval136 = 5348; // va_pp[0] (evMap[136])
    uint256 constant pEval137 = 5380; // va_pp[1] (evMap[137])
    uint256 constant pEval138 = 5412; // va_pp[2] (evMap[138])
    uint256 constant pEval139 = 5444; // va_pp[3] (evMap[139])
    uint256 constant pEval140 = 5476; // vd_pp[0] (evMap[140])
    uint256 constant pEval141 = 5508; // vd_pp[1] (evMap[141])
    uint256 constant pEval142 = 5540; // vd_pp[2] (evMap[142])
    uint256 constant pEval143 = 5572; // vd_pp[3] (evMap[143])
    uint256 constant pEval144 = 5604; // vc_pp[0] (evMap[144])
    uint256 constant pEval145 = 5636; // vc_pp[1] (evMap[145])
    uint256 constant pEval146 = 5668; // vc_pp[2] (evMap[146])
    uint256 constant pEval147 = 5700; // vc_pp[3] (evMap[147])
    uint256 constant pEval148 = 5732; // vb_pp_xor[0] (evMap[148])
    uint256 constant pEval149 = 5764; // vb_pp_xor[1] (evMap[149])
    uint256 constant pEval150 = 5796; // vb_pp_xor[2] (evMap[150])
    uint256 constant pEval151 = 5828; // vb_pp_xor[3] (evMap[151])
    uint256 constant pEval152 = 5860; // vb_pp_t (evMap[152])
    uint256 constant pEval153 = 5892; // d_inv (evMap[153])
    uint256 constant pEval154 = 5924; // mul_table (evMap[154])
    uint256 constant pEval155 = 5956; // mul_range (evMap[155])
    uint256 constant pEval156 = 5988; // gsum (evMap[156])
    uint256 constant pEval157 = 6020; // im_cluster[0] (evMap[157])
    uint256 constant pEval158 = 6052; // im_cluster[1] (evMap[158])
    uint256 constant pEval159 = 6084; // im_cluster[2] (evMap[159])
    uint256 constant pEval160 = 6116; // im_cluster[3] (evMap[160])
    uint256 constant pEval161 = 6148; // im_cluster[4] (evMap[161])
    uint256 constant pEval162 = 6180; // im_cluster[5] (evMap[162])
    uint256 constant pEval163 = 6212; // im_cluster[6] (evMap[163])
    uint256 constant pEval164 = 6244; // im_cluster[7] (evMap[164])
    uint256 constant pEval165 = 6276; // im_cluster[8] (evMap[165])
    uint256 constant pEval166 = 6308; // im_cluster[9] (evMap[166])
    uint256 constant pEval167 = 6340; // im_cluster[10] (evMap[167])
    uint256 constant pEval168 = 6372; // im_cluster[11] (evMap[168])
    uint256 constant pEval169 = 6404; // im_cluster[12] (evMap[169])
    uint256 constant pEval170 = 6436; // im_cluster[13] (evMap[170])
    uint256 constant pEval171 = 6468; // im_cluster[14] (evMap[171])
    uint256 constant pEval172 = 6500; // im_cluster[15] (evMap[172])
    uint256 constant pEval173 = 6532; // gprod (evMap[173])
    uint256 constant pEval174 = 6564; // im_low[0] (evMap[174])
    uint256 constant pEval175 = 6596; // im_low[1] (evMap[175])
    uint256 constant pEval176 = 6628; // im_low[2] (evMap[176])
    uint256 constant pEval177 = 6660; // im_low[3] (evMap[177])
    uint256 constant pEval178 = 6692; // im_low[4] (evMap[178])
    uint256 constant pEval179 = 6724; // Wrap.ImPol[0] (evMap[179])
    uint256 constant pEval180 = 6756; // Wrap.ImPol[1] (evMap[180])
    uint256 constant pEval182 = 6788; // st[0]w (evMap[182])
    uint256 constant pEval183 = 6820; // st[1]w (evMap[183])
    uint256 constant pEval184 = 6852; // st[2]w (evMap[184])
    uint256 constant pEval185 = 6884; // st[3]w (evMap[185])
    uint256 constant pEval186 = 6916; // st[4]w (evMap[186])
    uint256 constant pEval187 = 6948; // st[5]w (evMap[187])
    uint256 constant pEval188 = 6980; // st[6]w (evMap[188])
    uint256 constant pEval189 = 7012; // st[7]w (evMap[189])
    uint256 constant pEval190 = 7044; // st[8]w (evMap[190])
    uint256 constant pEval191 = 7076; // st[9]w (evMap[191])
    uint256 constant pEval192 = 7108; // st[10]w (evMap[192])
    uint256 constant pEval193 = 7140; // st[11]w (evMap[193])
    uint256 constant pEval194 = 7172; // st[12]w (evMap[194])
    uint256 constant pEval195 = 7204; // st[13]w (evMap[195])
    uint256 constant pEval196 = 7236; // st[14]w (evMap[196])
    uint256 constant pEval197 = 7268; // st[15]w (evMap[197])
    uint256 constant pInv = 7300; // inv = 1/(prod_i Z_T_i(y), i >= 1, times the Lagrange denominators)
    uint256 constant pInvZh = 7332; // invZh = 1/Z_H(xi)
    // Where the publics are, the unnamed `uint256[]` (pubSignals)
    uint256 constant pPublic = 7364;

    // Memory data, at absolute addresses from 0x80 (solidity.rs, MEM_BASE)
    uint256 constant pCh2_0 = 128; // challenge 0 of stage 2
    uint256 constant pCh2_1 = 160; // challenge 1 of stage 2
    uint256 constant pStdVc = 192; // std_vc
    uint256 constant pXiSeed = 224; // xiSeed (std_xi)
    uint256 constant pAlpha = 256; // alpha_S
    uint256 constant pY = 288; // y
    uint256 constant pXi = 320; // xi = xiSeed^powerW
    uint256 constant pXiN = 352; // xi^N
    uint256 constant pZh = 384; // Z_H(xi) = xi^N - 1
    uint256 constant pZi0 = 416; // Zi of boundaries[0], EveryRow
    uint256 constant pQ = 448; // Q(xi)
    uint256 constant pYk1 = 480; // y^1
    uint256 constant pYk2 = 512; // y^2
    uint256 constant pYk11 = 544; // y^11
    uint256 constant pYk12 = 576; // y^12
    uint256 constant pYk16 = 608; // y^16
    uint256 constant pYk19 = 640; // y^19
    uint256 constant pYk22 = 672; // y^22
    uint256 constant pYk32 = 704; // y^32
    uint256 constant pZ0 = 736; // xi*w^s of each offset s of k = 32, offsets [0]
    uint256 constant pZt0 = 768; // Z_T(y) of k = 32, offsets [0]
    uint256 constant pZ1 = 800; // xi*w^s of each offset s of k = 1, offsets [0, 1]
    uint256 constant pZt1 = 864; // Z_T(y) of k = 1, offsets [0, 1]
    uint256 constant pL1 = 896; // the CRT factor of each offset of k = 1, offsets [0, 1]
    uint256 constant pXiNeg1 = 960; // xi^-1
    uint256 constant pZ2 = 992; // xi*w^s of each offset s of k = 19, offsets [0]
    uint256 constant pZt2 = 1024; // Z_T(y) of k = 19, offsets [0]
    uint256 constant pZ3 = 1056; // xi*w^s of each offset s of k = 22, offsets [0]
    uint256 constant pZt3 = 1088; // Z_T(y) of k = 22, offsets [0]
    uint256 constant pZ4 = 1120; // xi*w^s of each offset s of k = 16, offsets [0, 1]
    uint256 constant pZt4 = 1184; // Z_T(y) of k = 16, offsets [0, 1]
    uint256 constant pL4 = 1216; // the CRT factor of each offset of k = 16, offsets [0, 1]
    uint256 constant pZ5 = 1280; // xi*w^s of each offset s of k = 2, offsets [-1, 0]
    uint256 constant pZt5 = 1344; // Z_T(y) of k = 2, offsets [-1, 0]
    uint256 constant pL5 = 1376; // the CRT factor of each offset of k = 2, offsets [-1, 0]
    uint256 constant pZ6 = 1440; // xi*w^s of each offset s of k = 11, offsets [0]
    uint256 constant pZt6 = 1472; // Z_T(y) of k = 11, offsets [0]
    uint256 constant pZ7 = 1504; // xi*w^s of each offset s of k = 12, offsets [0]
    uint256 constant pZt7 = 1536; // Z_T(y) of k = 12, offsets [0]
    uint256 constant pZ8 = 1568; // xi*w^s of each offset s of k = 1, offsets [0]
    uint256 constant pZt8 = 1600; // Z_T(y) of k = 1, offsets [0]
    uint256 constant pInvZt1 = 1632; // Z_T(y) of f1, then its inverse
    uint256 constant pInvZt2 = 1664; // Z_T(y) of f2, then its inverse
    uint256 constant pInvZt3 = 1696; // Z_T(y) of f3, then its inverse
    uint256 constant pInvZt4 = 1728; // Z_T(y) of f4, then its inverse
    uint256 constant pInvZt5 = 1760; // Z_T(y) of f5, then its inverse
    uint256 constant pInvZt6 = 1792; // Z_T(y) of f6, then its inverse
    uint256 constant pInvZt7 = 1824; // Z_T(y) of f7, then its inverse
    uint256 constant pInvZt8 = 1856; // Z_T(y) of f8, then its inverse
    uint256 constant pInvZt9 = 1888; // Z_T(y) of f9, then its inverse
    uint256 constant pInvZt10 = 1920; // Z_T(y) of f10, then its inverse
    uint256 constant pR0 = 1952; // r_0(y)
    uint256 constant pR1 = 1984; // r_1(y)
    uint256 constant pR2 = 2016; // r_2(y)
    uint256 constant pR3 = 2048; // r_3(y)
    uint256 constant pR4 = 2080; // r_4(y)
    uint256 constant pR5 = 2112; // r_5(y)
    uint256 constant pR6 = 2144; // r_6(y)
    uint256 constant pR7 = 2176; // r_7(y)
    uint256 constant pR8 = 2208; // r_8(y)
    uint256 constant pR9 = 2240; // r_9(y)
    uint256 constant pR10 = 2272; // r_10(y)
    uint256 constant pTmp = 2304; // the stored values of the qVerifier
    uint256 constant lastMem = 6144;

    // `proof` has no name: the contract reads its words at the constant offsets above.
    // False for a proof that fails a check; a revert when a precompile refuses its input (a point
    // off the curve or outside G1), which also consumes all the gas forwarded to it.
    function verifyProof(bytes32[230] calldata, uint256[1] calldata) public view returns (bool) {
        assembly {
            mstore(0x60, q)
            // The proof is rejected: verifyProof returns false.
            function fail() {
                mstore(0, 0)
                return(0, 0x20)
            }

            // A precompile failed (out of gas, missing, or refusing its input): a revert, not false,
            // so that running out of gas there is no verdict and eth_estimateGas finds the limit.
            function precompileFailed() {
                revert(0, 0)
            }

            // elements.js, frFromObject: every scalar below r. bad is whether one is not, accumulated
            // over them without a branch each.
            function checkFields(bad) {
                if bad {
                    fail()
                }
            }

            // elements.js, g1FromObject: not the point at infinity (0, 0). Every point of the proof
            // is one of computeP's MSM, and G1MSM refuses one with a coordinate not below the base
            // field's q, off the curve or not in G1 (BLS12-381's cofactor is not 1).
            function checkPoint(p) {
                if iszero(or(or(calldataload(p), calldataload(add(p, 32))), calldataload(add(p, 64)))) {
                    fail()
                }
            }

            // transcript.js, addPolCommitment: a point the transcript absorbs has no coordinate
            // whose top 64 bits are 0.
            function checkAbsorbed(p) {
                if or(iszero(shr(192, calldataload(p))), iszero(shr(192, calldataload(add(p, fqBytes))))) {
                    fail()
                }
            }

            // STEPS 1-3 (verify.js; proof.js, fromObjectProof and fromObjectPublics): the
            // commitments, W and W' in G1; the evaluations, the pieces of Q, inv, invZh (and the
            // auxiliary inverses) and the publics in Fr. The lengths are the vkey's, fixed by the
            // types of the arguments; the vkey is this contract's constants.
            function checkInput() {
                checkPoint(4)
                checkPoint(100)
                checkPoint(196)
                checkPoint(292)
                checkPoint(388)
                checkPoint(484)
                checkPoint(580)
                checkPoint(676)
                checkPoint(772)
                checkPoint(868)
                // Those the transcript absorbs: the commitments and W (challenges.js).
                checkAbsorbed(4)
                checkAbsorbed(100)
                checkAbsorbed(196)
                checkAbsorbed(292)
                checkAbsorbed(388)
                checkAbsorbed(484)
                checkAbsorbed(580)
                checkAbsorbed(676)
                checkAbsorbed(772)
                let r := mload(0x60)
                let bad := 0
                bad := or(bad, iszero(lt(calldataload(964), r)))
                bad := or(bad, iszero(lt(calldataload(996), r)))
                bad := or(bad, iszero(lt(calldataload(1028), r)))
                bad := or(bad, iszero(lt(calldataload(1060), r)))
                bad := or(bad, iszero(lt(calldataload(1092), r)))
                bad := or(bad, iszero(lt(calldataload(1124), r)))
                bad := or(bad, iszero(lt(calldataload(1156), r)))
                bad := or(bad, iszero(lt(calldataload(1188), r)))
                bad := or(bad, iszero(lt(calldataload(1220), r)))
                bad := or(bad, iszero(lt(calldataload(1252), r)))
                bad := or(bad, iszero(lt(calldataload(1284), r)))
                bad := or(bad, iszero(lt(calldataload(1316), r)))
                bad := or(bad, iszero(lt(calldataload(1348), r)))
                bad := or(bad, iszero(lt(calldataload(1380), r)))
                bad := or(bad, iszero(lt(calldataload(1412), r)))
                bad := or(bad, iszero(lt(calldataload(1444), r)))
                bad := or(bad, iszero(lt(calldataload(1476), r)))
                bad := or(bad, iszero(lt(calldataload(1508), r)))
                bad := or(bad, iszero(lt(calldataload(1540), r)))
                bad := or(bad, iszero(lt(calldataload(1572), r)))
                bad := or(bad, iszero(lt(calldataload(1604), r)))
                bad := or(bad, iszero(lt(calldataload(1636), r)))
                bad := or(bad, iszero(lt(calldataload(1668), r)))
                bad := or(bad, iszero(lt(calldataload(1700), r)))
                bad := or(bad, iszero(lt(calldataload(1732), r)))
                bad := or(bad, iszero(lt(calldataload(1764), r)))
                bad := or(bad, iszero(lt(calldataload(1796), r)))
                bad := or(bad, iszero(lt(calldataload(1828), r)))
                bad := or(bad, iszero(lt(calldataload(1860), r)))
                bad := or(bad, iszero(lt(calldataload(1892), r)))
                bad := or(bad, iszero(lt(calldataload(1924), r)))
                bad := or(bad, iszero(lt(calldataload(1956), r)))
                bad := or(bad, iszero(lt(calldataload(1988), r)))
                bad := or(bad, iszero(lt(calldataload(2020), r)))
                bad := or(bad, iszero(lt(calldataload(2052), r)))
                bad := or(bad, iszero(lt(calldataload(2084), r)))
                bad := or(bad, iszero(lt(calldataload(2116), r)))
                bad := or(bad, iszero(lt(calldataload(2148), r)))
                bad := or(bad, iszero(lt(calldataload(2180), r)))
                bad := or(bad, iszero(lt(calldataload(2212), r)))
                bad := or(bad, iszero(lt(calldataload(2244), r)))
                bad := or(bad, iszero(lt(calldataload(2276), r)))
                bad := or(bad, iszero(lt(calldataload(2308), r)))
                bad := or(bad, iszero(lt(calldataload(2340), r)))
                bad := or(bad, iszero(lt(calldataload(2372), r)))
                bad := or(bad, iszero(lt(calldataload(2404), r)))
                bad := or(bad, iszero(lt(calldataload(2436), r)))
                bad := or(bad, iszero(lt(calldataload(2468), r)))
                bad := or(bad, iszero(lt(calldataload(2500), r)))
                bad := or(bad, iszero(lt(calldataload(2532), r)))
                bad := or(bad, iszero(lt(calldataload(2564), r)))
                bad := or(bad, iszero(lt(calldataload(2596), r)))
                bad := or(bad, iszero(lt(calldataload(2628), r)))
                bad := or(bad, iszero(lt(calldataload(2660), r)))
                bad := or(bad, iszero(lt(calldataload(2692), r)))
                bad := or(bad, iszero(lt(calldataload(2724), r)))
                bad := or(bad, iszero(lt(calldataload(2756), r)))
                bad := or(bad, iszero(lt(calldataload(2788), r)))
                bad := or(bad, iszero(lt(calldataload(2820), r)))
                bad := or(bad, iszero(lt(calldataload(2852), r)))
                bad := or(bad, iszero(lt(calldataload(2884), r)))
                bad := or(bad, iszero(lt(calldataload(2916), r)))
                bad := or(bad, iszero(lt(calldataload(2948), r)))
                bad := or(bad, iszero(lt(calldataload(2980), r)))
                bad := or(bad, iszero(lt(calldataload(3012), r)))
                bad := or(bad, iszero(lt(calldataload(3044), r)))
                bad := or(bad, iszero(lt(calldataload(3076), r)))
                bad := or(bad, iszero(lt(calldataload(3108), r)))
                bad := or(bad, iszero(lt(calldataload(3140), r)))
                bad := or(bad, iszero(lt(calldataload(3172), r)))
                bad := or(bad, iszero(lt(calldataload(3204), r)))
                bad := or(bad, iszero(lt(calldataload(3236), r)))
                bad := or(bad, iszero(lt(calldataload(3268), r)))
                bad := or(bad, iszero(lt(calldataload(3300), r)))
                bad := or(bad, iszero(lt(calldataload(3332), r)))
                bad := or(bad, iszero(lt(calldataload(3364), r)))
                bad := or(bad, iszero(lt(calldataload(3396), r)))
                bad := or(bad, iszero(lt(calldataload(3428), r)))
                bad := or(bad, iszero(lt(calldataload(3460), r)))
                bad := or(bad, iszero(lt(calldataload(3492), r)))
                bad := or(bad, iszero(lt(calldataload(3524), r)))
                bad := or(bad, iszero(lt(calldataload(3556), r)))
                bad := or(bad, iszero(lt(calldataload(3588), r)))
                bad := or(bad, iszero(lt(calldataload(3620), r)))
                bad := or(bad, iszero(lt(calldataload(3652), r)))
                bad := or(bad, iszero(lt(calldataload(3684), r)))
                bad := or(bad, iszero(lt(calldataload(3716), r)))
                bad := or(bad, iszero(lt(calldataload(3748), r)))
                bad := or(bad, iszero(lt(calldataload(3780), r)))
                bad := or(bad, iszero(lt(calldataload(3812), r)))
                bad := or(bad, iszero(lt(calldataload(3844), r)))
                bad := or(bad, iszero(lt(calldataload(3876), r)))
                bad := or(bad, iszero(lt(calldataload(3908), r)))
                bad := or(bad, iszero(lt(calldataload(3940), r)))
                bad := or(bad, iszero(lt(calldataload(3972), r)))
                bad := or(bad, iszero(lt(calldataload(4004), r)))
                bad := or(bad, iszero(lt(calldataload(4036), r)))
                bad := or(bad, iszero(lt(calldataload(4068), r)))
                bad := or(bad, iszero(lt(calldataload(4100), r)))
                bad := or(bad, iszero(lt(calldataload(4132), r)))
                bad := or(bad, iszero(lt(calldataload(4164), r)))
                bad := or(bad, iszero(lt(calldataload(4196), r)))
                bad := or(bad, iszero(lt(calldataload(4228), r)))
                bad := or(bad, iszero(lt(calldataload(4260), r)))
                bad := or(bad, iszero(lt(calldataload(4292), r)))
                bad := or(bad, iszero(lt(calldataload(4324), r)))
                bad := or(bad, iszero(lt(calldataload(4356), r)))
                bad := or(bad, iszero(lt(calldataload(4388), r)))
                bad := or(bad, iszero(lt(calldataload(4420), r)))
                bad := or(bad, iszero(lt(calldataload(4452), r)))
                bad := or(bad, iszero(lt(calldataload(4484), r)))
                bad := or(bad, iszero(lt(calldataload(4516), r)))
                bad := or(bad, iszero(lt(calldataload(4548), r)))
                bad := or(bad, iszero(lt(calldataload(4580), r)))
                bad := or(bad, iszero(lt(calldataload(4612), r)))
                bad := or(bad, iszero(lt(calldataload(4644), r)))
                bad := or(bad, iszero(lt(calldataload(4676), r)))
                bad := or(bad, iszero(lt(calldataload(4708), r)))
                bad := or(bad, iszero(lt(calldataload(4740), r)))
                bad := or(bad, iszero(lt(calldataload(4772), r)))
                bad := or(bad, iszero(lt(calldataload(4804), r)))
                bad := or(bad, iszero(lt(calldataload(4836), r)))
                bad := or(bad, iszero(lt(calldataload(4868), r)))
                bad := or(bad, iszero(lt(calldataload(4900), r)))
                bad := or(bad, iszero(lt(calldataload(4932), r)))
                bad := or(bad, iszero(lt(calldataload(4964), r)))
                bad := or(bad, iszero(lt(calldataload(4996), r)))
                bad := or(bad, iszero(lt(calldataload(5028), r)))
                bad := or(bad, iszero(lt(calldataload(5060), r)))
                bad := or(bad, iszero(lt(calldataload(5092), r)))
                bad := or(bad, iszero(lt(calldataload(5124), r)))
                bad := or(bad, iszero(lt(calldataload(5156), r)))
                bad := or(bad, iszero(lt(calldataload(5188), r)))
                bad := or(bad, iszero(lt(calldataload(5220), r)))
                bad := or(bad, iszero(lt(calldataload(5252), r)))
                bad := or(bad, iszero(lt(calldataload(5284), r)))
                bad := or(bad, iszero(lt(calldataload(5316), r)))
                bad := or(bad, iszero(lt(calldataload(5348), r)))
                bad := or(bad, iszero(lt(calldataload(5380), r)))
                bad := or(bad, iszero(lt(calldataload(5412), r)))
                bad := or(bad, iszero(lt(calldataload(5444), r)))
                bad := or(bad, iszero(lt(calldataload(5476), r)))
                bad := or(bad, iszero(lt(calldataload(5508), r)))
                bad := or(bad, iszero(lt(calldataload(5540), r)))
                bad := or(bad, iszero(lt(calldataload(5572), r)))
                bad := or(bad, iszero(lt(calldataload(5604), r)))
                bad := or(bad, iszero(lt(calldataload(5636), r)))
                bad := or(bad, iszero(lt(calldataload(5668), r)))
                bad := or(bad, iszero(lt(calldataload(5700), r)))
                bad := or(bad, iszero(lt(calldataload(5732), r)))
                bad := or(bad, iszero(lt(calldataload(5764), r)))
                bad := or(bad, iszero(lt(calldataload(5796), r)))
                bad := or(bad, iszero(lt(calldataload(5828), r)))
                bad := or(bad, iszero(lt(calldataload(5860), r)))
                bad := or(bad, iszero(lt(calldataload(5892), r)))
                bad := or(bad, iszero(lt(calldataload(5924), r)))
                bad := or(bad, iszero(lt(calldataload(5956), r)))
                bad := or(bad, iszero(lt(calldataload(5988), r)))
                bad := or(bad, iszero(lt(calldataload(6020), r)))
                bad := or(bad, iszero(lt(calldataload(6052), r)))
                bad := or(bad, iszero(lt(calldataload(6084), r)))
                bad := or(bad, iszero(lt(calldataload(6116), r)))
                bad := or(bad, iszero(lt(calldataload(6148), r)))
                bad := or(bad, iszero(lt(calldataload(6180), r)))
                bad := or(bad, iszero(lt(calldataload(6212), r)))
                bad := or(bad, iszero(lt(calldataload(6244), r)))
                bad := or(bad, iszero(lt(calldataload(6276), r)))
                bad := or(bad, iszero(lt(calldataload(6308), r)))
                bad := or(bad, iszero(lt(calldataload(6340), r)))
                bad := or(bad, iszero(lt(calldataload(6372), r)))
                bad := or(bad, iszero(lt(calldataload(6404), r)))
                bad := or(bad, iszero(lt(calldataload(6436), r)))
                bad := or(bad, iszero(lt(calldataload(6468), r)))
                bad := or(bad, iszero(lt(calldataload(6500), r)))
                bad := or(bad, iszero(lt(calldataload(6532), r)))
                bad := or(bad, iszero(lt(calldataload(6564), r)))
                bad := or(bad, iszero(lt(calldataload(6596), r)))
                bad := or(bad, iszero(lt(calldataload(6628), r)))
                bad := or(bad, iszero(lt(calldataload(6660), r)))
                bad := or(bad, iszero(lt(calldataload(6692), r)))
                bad := or(bad, iszero(lt(calldataload(6724), r)))
                bad := or(bad, iszero(lt(calldataload(6756), r)))
                bad := or(bad, iszero(lt(calldataload(6788), r)))
                bad := or(bad, iszero(lt(calldataload(6820), r)))
                bad := or(bad, iszero(lt(calldataload(6852), r)))
                bad := or(bad, iszero(lt(calldataload(6884), r)))
                bad := or(bad, iszero(lt(calldataload(6916), r)))
                bad := or(bad, iszero(lt(calldataload(6948), r)))
                bad := or(bad, iszero(lt(calldataload(6980), r)))
                bad := or(bad, iszero(lt(calldataload(7012), r)))
                bad := or(bad, iszero(lt(calldataload(7044), r)))
                bad := or(bad, iszero(lt(calldataload(7076), r)))
                bad := or(bad, iszero(lt(calldataload(7108), r)))
                bad := or(bad, iszero(lt(calldataload(7140), r)))
                bad := or(bad, iszero(lt(calldataload(7172), r)))
                bad := or(bad, iszero(lt(calldataload(7204), r)))
                bad := or(bad, iszero(lt(calldataload(7236), r)))
                bad := or(bad, iszero(lt(calldataload(7268), r)))
                bad := or(bad, iszero(lt(calldataload(7300), r)))
                bad := or(bad, iszero(lt(calldataload(7332), r)))
                bad := or(bad, iszero(lt(calldataload(7364), r)))
                checkFields(bad)
            }

            // STEP 4: challenges.js, computeChallenges, the transcript. Its buffer, pT,
            // holds what is absorbed since the last squeeze, which is keccak256 of it mod r and
            // then the buffer's only value (transcript.js, squeeze).
            function computeChallenges() {
                let pT := mload(0x40)
                let c
                // Step 1: digest mod r, the number of instances of the AIR (1), the publics
                mstore(pT, DIGEST)
                mstore(add(pT, 32), 1)
                calldatacopy(add(pT, 64), pPublic, 32)
                // Step 2, stage 1: the commitments of its f
                calldatacopy(add(pT, 96), pF3, 384)
                // challenge 0 of stage 2
                c := mod(keccak256(pT, 480), mload(0x60))
                mstore(pCh2_0, c)
                mstore(pT, c)
                // challenge 1 of stage 2
                c := mod(keccak256(pT, 32), mload(0x60))
                mstore(pCh2_1, c)
                mstore(pT, c)
                // Step 2, stage 2: the commitments of its f
                calldatacopy(add(pT, 32), pF7, 288)
                // Step 3: std_vc; the commitments of Q; xiSeed
                c := mod(keccak256(pT, 320), mload(0x60))
                mstore(pStdVc, c)
                mstore(pT, c)
                calldatacopy(add(pT, 32), pF10, 96)
                c := mod(keccak256(pT, 128), mload(0x60))
                mstore(pXiSeed, c)
                mstore(pT, c)
                // Step 4: the evaluations, in the order of the proof, and the pieces of Q
                calldatacopy(add(pT, 32), pEval2, 6336)
                c := mod(keccak256(pT, 6368), mload(0x60))
                mstore(pAlpha, c)
                mstore(pT, c)
                // Step 5: [W]_1; y
                calldatacopy(add(pT, 32), pW, 96)
                c := mod(keccak256(pT, 128), mload(0x60))
                mstore(pY, c)
                mstore(pT, c)
            }

            // b^e mod r.
            function powMod(b, e) -> result {
                result := 1
                for { } gt(e, 0) { e := shr(1, e) } {
                    if and(e, 1) {
                        result := mulmod(result, b, mload(0x60))
                    }
                    b := mulmod(b, b, mload(0x60))
                }
            }

            // STEP 5 (verify.js): xi = xiSeed^powerW, and Z_H(xi) = xi^N - 1 checked against the
            // proof's invZh.
            function computeZh() {
                let xi := powMod(mload(pXiSeed), powerW)
                mstore(pXi, xi)
                let xin := xi
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                xin := mulmod(xin, xin, mload(0x60))
                mstore(pXiN, xin)
                let zh := addmod(xin, sub(mload(0x60), 1), mload(0x60))
                mstore(pZh, zh)
                if iszero(eq(mulmod(zh, calldataload(pInvZh), mload(0x60)), 1)) {
                    fail()
                }
            }

            // STEP 5: qverifier.js, computeZi, Zi(D) at xi for each boundary D:
            // 1/Z_H(xi) for everyRow, Z_H(xi)/Z_D(xi) for the others.
            function computeZi() {
                let xi := mload(pXi)
                let zh := mload(pZh)
                // boundaries[0], everyRow: 1/Z_H(xi): the proof's invZh
                mstore(pZi0, calldataload(pInvZh))
            }

            // STEP 5: verify.js, computeQ, and qverifier.js, executeCode: Q(xi) with the vkey's
            // qVerifier, the STARK's fold of the constraints, over the evaluations.
            function computeQ() {
                mstore(add(pTmp, 0), addmod(addmod(addmod(addmod(addmod(addmod(addmod(calldataload(pEval27), calldataload(pEval28), mload(0x60)), calldataload(pEval29), mload(0x60)), calldataload(pEval30), mload(0x60)), calldataload(pEval31), mload(0x60)), calldataload(pEval32), mload(0x60)), calldataload(pEval33), mload(0x60)), calldataload(pEval34), mload(0x60)))
                mstore(add(pTmp, 32), addmod(calldataload(pEval101), mulmod(calldataload(pEval102), 65536, mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 64), addmod(mulmod(mload(add(pTmp, 0)), mload(add(pTmp, 32)), mload(0x60)), sub(mload(0x60), addmod(addmod(addmod(addmod(addmod(addmod(addmod(mulmod(calldataload(pEval27), calldataload(pEval85), mload(0x60)), mulmod(calldataload(pEval28), calldataload(pEval86), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval29), calldataload(pEval87), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval30), calldataload(pEval88), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval31), calldataload(pEval85), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval32), calldataload(pEval86), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval33), calldataload(pEval87), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval34), calldataload(pEval88), mload(0x60)), mload(0x60))), mload(0x60)))
                mstore(add(pTmp, 96), addmod(addmod(addmod(calldataload(pEval104), mulmod(calldataload(pEval105), 256, mload(0x60)), mload(0x60)), mulmod(65536, calldataload(pEval106), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval107), 16777216, mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 128), addmod(mulmod(mload(add(pTmp, 0)), mload(add(pTmp, 96)), mload(0x60)), sub(mload(0x60), addmod(addmod(addmod(addmod(addmod(addmod(addmod(mulmod(calldataload(pEval27), calldataload(pEval89), mload(0x60)), mulmod(calldataload(pEval28), calldataload(pEval90), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval29), calldataload(pEval91), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval30), calldataload(pEval92), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval31), calldataload(pEval90), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval32), calldataload(pEval91), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval33), calldataload(pEval92), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval34), calldataload(pEval89), mload(0x60)), mload(0x60))), mload(0x60)))
                mstore(add(pTmp, 160), addmod(mulmod(mload(add(pTmp, 0)), calldataload(pEval103), mload(0x60)), sub(mload(0x60), addmod(addmod(addmod(addmod(addmod(addmod(addmod(mulmod(calldataload(pEval27), calldataload(pEval93), mload(0x60)), mulmod(calldataload(pEval28), calldataload(pEval94), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval29), calldataload(pEval95), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval30), calldataload(pEval96), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval31), calldataload(pEval95), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval32), calldataload(pEval96), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval33), calldataload(pEval93), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval34), calldataload(pEval94), mload(0x60)), mload(0x60))), mload(0x60)))
                mstore(add(pTmp, 192), addmod(addmod(addmod(calldataload(pEval108), mulmod(256, calldataload(pEval109), mload(0x60)), mload(0x60)), mulmod(65536, calldataload(pEval110), mload(0x60)), mload(0x60)), mulmod(16777216, calldataload(pEval111), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 224), addmod(mulmod(mload(add(pTmp, 0)), mload(add(pTmp, 192)), mload(0x60)), sub(mload(0x60), addmod(addmod(addmod(addmod(addmod(addmod(addmod(mulmod(calldataload(pEval27), calldataload(pEval97), mload(0x60)), mulmod(calldataload(pEval28), calldataload(pEval98), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval29), calldataload(pEval99), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval30), calldataload(pEval100), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval31), calldataload(pEval100), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval32), calldataload(pEval97), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval33), calldataload(pEval98), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval34), calldataload(pEval99), mload(0x60)), mload(0x60))), mload(0x60)))
                mstore(add(pTmp, 256), addmod(addmod(addmod(calldataload(pEval116), mulmod(256, calldataload(pEval117), mload(0x60)), mload(0x60)), mulmod(65536, calldataload(pEval118), mload(0x60)), mload(0x60)), mulmod(16777216, calldataload(pEval119), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 288), addmod(calldataload(pEval112), mulmod(65536, calldataload(pEval113), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 32), addmod(addmod(addmod(mload(add(pTmp, 256)), sub(mload(0x60), mload(add(pTmp, 32))), mload(0x60)), sub(mload(0x60), mload(add(pTmp, 96))), mload(0x60)), sub(mload(0x60), mload(add(pTmp, 288))), mload(0x60)))
                mstore(add(pTmp, 320), addmod(addmod(addmod(calldataload(pEval124), mulmod(256, calldataload(pEval125), mload(0x60)), mload(0x60)), mulmod(65536, calldataload(pEval126), mload(0x60)), mload(0x60)), mulmod(16777216, calldataload(pEval127), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 352), addmod(addmod(addmod(calldataload(pEval120), mulmod(256, calldataload(pEval121), mload(0x60)), mload(0x60)), mulmod(65536, calldataload(pEval122), mload(0x60)), mload(0x60)), mulmod(16777216, calldataload(pEval123), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 384), addmod(addmod(mload(add(pTmp, 320)), sub(mload(0x60), calldataload(pEval103)), mload(0x60)), sub(mload(0x60), mload(add(pTmp, 352))), mload(0x60)))
                mstore(add(pTmp, 416), addmod(addmod(addmod(calldataload(pEval136), mulmod(256, calldataload(pEval137), mload(0x60)), mload(0x60)), mulmod(65536, calldataload(pEval138), mload(0x60)), mload(0x60)), mulmod(16777216, calldataload(pEval139), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 448), addmod(calldataload(pEval131), calldataload(pEval132), mload(0x60)))
                mstore(add(pTmp, 480), addmod(calldataload(pEval133), calldataload(pEval134), mload(0x60)))
                mstore(add(pTmp, 512), addmod(calldataload(pEval128), calldataload(pEval135), mload(0x60)))
                mstore(add(pTmp, 544), addmod(calldataload(pEval129), calldataload(pEval130), mload(0x60)))
                mstore(add(pTmp, 576), addmod(calldataload(pEval114), mulmod(65536, calldataload(pEval115), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 608), addmod(addmod(addmod(mload(add(pTmp, 416)), sub(mload(0x60), mload(add(pTmp, 256))), mload(0x60)), sub(mload(0x60), addmod(addmod(addmod(mload(add(pTmp, 448)), mulmod(256, mload(add(pTmp, 480)), mload(0x60)), mload(0x60)), mulmod(65536, mload(add(pTmp, 512)), mload(0x60)), mload(0x60)), mulmod(16777216, mload(add(pTmp, 544)), mload(0x60)), mload(0x60))), mload(0x60)), sub(mload(0x60), mload(add(pTmp, 576))), mload(0x60)))
                mstore(add(pTmp, 640), addmod(addmod(addmod(calldataload(pEval144), mulmod(256, calldataload(pEval145), mload(0x60)), mload(0x60)), mulmod(65536, calldataload(pEval146), mload(0x60)), mload(0x60)), mulmod(16777216, calldataload(pEval147), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 672), addmod(addmod(addmod(calldataload(pEval140), mulmod(256, calldataload(pEval141), mload(0x60)), mload(0x60)), mulmod(65536, calldataload(pEval142), mload(0x60)), mload(0x60)), mulmod(16777216, calldataload(pEval143), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 704), addmod(addmod(mload(add(pTmp, 640)), sub(mload(0x60), mload(add(pTmp, 320))), mload(0x60)), sub(mload(0x60), mload(add(pTmp, 672))), mload(0x60)))
                mstore(add(pTmp, 736), addmod(mload(add(pTmp, 0)), calldataload(pEval35), mload(0x60)))
                mstore(add(pTmp, 768), addmod(mload(add(pTmp, 416)), sub(mload(0x60), calldataload(pEval85)), mload(0x60)))
                mstore(add(pTmp, 800), addmod(mload(add(pTmp, 416)), sub(mload(0x60), calldataload(pEval86)), mload(0x60)))
                mstore(add(pTmp, 832), addmod(mload(add(pTmp, 416)), sub(mload(0x60), calldataload(pEval87)), mload(0x60)))
                mstore(add(pTmp, 864), addmod(mload(add(pTmp, 416)), sub(mload(0x60), calldataload(pEval88)), mload(0x60)))
                mstore(add(pTmp, 896), addmod(calldataload(pEval152), addmod(mulmod(2, addmod(addmod(addmod(calldataload(pEval149), mulmod(256, calldataload(pEval150), mload(0x60)), mload(0x60)), mulmod(65536, calldataload(pEval151), mload(0x60)), mload(0x60)), mulmod(16777216, calldataload(pEval148), mload(0x60)), mload(0x60)), mload(0x60)), sub(mload(0x60), mulmod(4294967296, calldataload(pEval152), mload(0x60))), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 928), addmod(mload(add(pTmp, 896)), sub(mload(0x60), calldataload(pEval89)), mload(0x60)))
                mstore(add(pTmp, 960), addmod(mload(add(pTmp, 896)), sub(mload(0x60), calldataload(pEval90)), mload(0x60)))
                mstore(add(pTmp, 992), addmod(mload(add(pTmp, 896)), sub(mload(0x60), calldataload(pEval91)), mload(0x60)))
                mstore(add(pTmp, 896), addmod(mload(add(pTmp, 896)), sub(mload(0x60), calldataload(pEval92)), mload(0x60)))
                mstore(add(pTmp, 1024), addmod(mload(add(pTmp, 640)), sub(mload(0x60), calldataload(pEval93)), mload(0x60)))
                mstore(add(pTmp, 1056), addmod(mload(add(pTmp, 640)), sub(mload(0x60), calldataload(pEval94)), mload(0x60)))
                mstore(add(pTmp, 1088), addmod(mload(add(pTmp, 640)), sub(mload(0x60), calldataload(pEval95)), mload(0x60)))
                mstore(add(pTmp, 640), addmod(mload(add(pTmp, 640)), sub(mload(0x60), calldataload(pEval96)), mload(0x60)))
                mstore(add(pTmp, 1120), addmod(mload(add(pTmp, 672)), sub(mload(0x60), calldataload(pEval97)), mload(0x60)))
                mstore(add(pTmp, 1152), addmod(mload(add(pTmp, 672)), sub(mload(0x60), calldataload(pEval98)), mload(0x60)))
                mstore(add(pTmp, 1184), addmod(mload(add(pTmp, 672)), sub(mload(0x60), calldataload(pEval99)), mload(0x60)))
                mstore(add(pTmp, 672), addmod(mload(add(pTmp, 672)), sub(mload(0x60), calldataload(pEval100)), mload(0x60)))
                mstore(add(pTmp, 1216), addmod(1, sub(mload(0x60), calldataload(pEval69)), mload(0x60)))
                mstore(add(pTmp, 1248), mulmod(4294967296, mload(add(pTmp, 576)), mload(0x60)))
                mstore(add(pTmp, 1280), addmod(calldataload(pEval67), sub(mload(0x60), mload(add(pTmp, 288))), mload(0x60)))
                mstore(add(pTmp, 1312), addmod(calldataload(pEval36), calldataload(pEval38), mload(0x60)))
                mstore(add(pTmp, 1344), addmod(calldataload(pEval38), addmod(calldataload(pEval36), calldataload(pEval37), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 1376), addmod(calldataload(pEval38), calldataload(pEval37), mload(0x60)))
                mstore(add(pTmp, 1408), addmod(addmod(addmod(addmod(addmod(addmod(addmod(calldataload(pEval47), calldataload(pEval48), mload(0x60)), calldataload(pEval49), mload(0x60)), calldataload(pEval50), mload(0x60)), calldataload(pEval51), mload(0x60)), calldataload(pEval52), mload(0x60)), calldataload(pEval53), mload(0x60)), calldataload(pEval54), mload(0x60)))
                mstore(add(pTmp, 96), addmod(mulmod(mload(add(pTmp, 96)), mload(add(pTmp, 1408)), mload(0x60)), sub(mload(0x60), addmod(addmod(addmod(addmod(addmod(addmod(addmod(mulmod(calldataload(pEval85), calldataload(pEval47), mload(0x60)), mulmod(calldataload(pEval87), calldataload(pEval48), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval89), calldataload(pEval49), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval91), calldataload(pEval50), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval93), calldataload(pEval51), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval95), calldataload(pEval52), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval97), calldataload(pEval53), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval99), calldataload(pEval54), mload(0x60)), mload(0x60))), mload(0x60)))
                mstore(add(pTmp, 352), addmod(mulmod(mload(add(pTmp, 352)), mload(add(pTmp, 1408)), mload(0x60)), sub(mload(0x60), addmod(addmod(addmod(addmod(addmod(addmod(addmod(mulmod(calldataload(pEval86), calldataload(pEval47), mload(0x60)), mulmod(calldataload(pEval88), calldataload(pEval48), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval90), calldataload(pEval49), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval92), calldataload(pEval50), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval94), calldataload(pEval51), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval96), calldataload(pEval52), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval98), calldataload(pEval53), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval100), calldataload(pEval54), mload(0x60)), mload(0x60))), mload(0x60)))
                mstore(add(pTmp, 1440), addmod(mload(add(pTmp, 1408)), sub(mload(0x60), calldataload(pEval55)), mload(0x60)))
                mstore(add(pTmp, 1472), addmod(calldataload(pEval67), sub(mload(0x60), mload(add(pTmp, 256))), mload(0x60)))
                mstore(add(pTmp, 1504), mulmod(calldataload(pEval68), calldataload(pEval55), mload(0x60)))
                mstore(add(pTmp, 1536), addmod(1, sub(mload(0x60), calldataload(pEval68)), mload(0x60)))
                mstore(add(pTmp, 1568), addmod(mload(add(pTmp, 416)), sub(mload(0x60), 4294967295), mload(0x60)))
                mstore(add(pTmp, 1600), addmod(addmod(mulmod(calldataload(pEval70), mload(pCh2_0), mload(0x60)), 250, mload(0x60)), mload(pCh2_1), mload(0x60)))
                mstore(add(pTmp, 1632), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval71), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 1664), mulmod(mload(add(pTmp, 1600)), mload(add(pTmp, 1632)), mload(0x60)))
                mstore(add(pTmp, 1696), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval72), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 1728), addmod(0, sub(mload(0x60), calldataload(pEval26)), mload(0x60)))
                mstore(add(pTmp, 1760), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval74), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 1792), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval75), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 1824), mulmod(mload(add(pTmp, 1760)), mload(add(pTmp, 1792)), mload(0x60)))
                mstore(add(pTmp, 1856), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval76), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 1888), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval77), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 1920), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval78), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 1952), mulmod(mload(add(pTmp, 1888)), mload(add(pTmp, 1920)), mload(0x60)))
                mstore(add(pTmp, 1984), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval80), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2016), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval81), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2048), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval82), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2080), mulmod(mload(add(pTmp, 2016)), mload(add(pTmp, 2048)), mload(0x60)))
                mstore(add(pTmp, 2112), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval83), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2144), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval84), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2176), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval101), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2208), mulmod(mload(add(pTmp, 2144)), mload(add(pTmp, 2176)), mload(0x60)))
                mstore(add(pTmp, 2240), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval112), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2272), addmod(0, sub(mload(0x60), mload(add(pTmp, 0))), mload(0x60)))
                mstore(add(pTmp, 2304), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval114), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2336), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval102), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2368), mulmod(mload(add(pTmp, 2304)), mload(add(pTmp, 2336)), mload(0x60)))
                mstore(add(pTmp, 2400), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval113), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2432), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval115), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2464), addmod(mload(pCh2_1), addmod(mulmod(mload(pCh2_0), addmod(calldataload(pEval108), mulmod(mload(pCh2_0), addmod(calldataload(pEval116), mulmod(mload(pCh2_0), mulmod(calldataload(pEval122), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), 1000, mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2496), mulmod(mload(add(pTmp, 2432)), mload(add(pTmp, 2464)), mload(0x60)))
                mstore(add(pTmp, 2528), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(calldataload(pEval109), mulmod(mload(pCh2_0), addmod(calldataload(pEval117), mulmod(mload(pCh2_0), mulmod(calldataload(pEval123), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2560), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(calldataload(pEval110), mulmod(mload(pCh2_0), addmod(calldataload(pEval118), mulmod(mload(pCh2_0), mulmod(calldataload(pEval120), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2592), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(calldataload(pEval111), mulmod(mload(pCh2_0), addmod(calldataload(pEval119), mulmod(mload(pCh2_0), mulmod(calldataload(pEval121), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2624), mulmod(mload(add(pTmp, 2560)), mload(add(pTmp, 2592)), mload(0x60)))
                mstore(add(pTmp, 2656), mulmod(mload(pCh2_0), addmod(calldataload(pEval104), mulmod(mload(pCh2_0), addmod(calldataload(pEval124), mulmod(mload(pCh2_0), addmod(mulmod(mload(pCh2_0), addmod(calldataload(pEval128), mulmod(calldataload(pEval129), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), 12, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2656), addmod(mload(pCh2_1), addmod(1000, mload(add(pTmp, 2656)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2688), mulmod(mload(pCh2_0), addmod(calldataload(pEval105), mulmod(mload(pCh2_0), addmod(calldataload(pEval125), mulmod(mload(pCh2_0), addmod(12, mulmod(mload(pCh2_0), addmod(calldataload(pEval130), mulmod(calldataload(pEval131), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2688), addmod(mload(pCh2_1), addmod(1000, mload(add(pTmp, 2688)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2720), mulmod(mload(pCh2_0), addmod(calldataload(pEval106), mulmod(mload(pCh2_0), addmod(calldataload(pEval126), mulmod(mload(pCh2_0), addmod(12, mulmod(mload(pCh2_0), addmod(calldataload(pEval132), mulmod(calldataload(pEval133), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2720), addmod(mload(pCh2_1), addmod(1000, mload(add(pTmp, 2720)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2752), mulmod(mload(add(pTmp, 2688)), mload(add(pTmp, 2720)), mload(0x60)))
                mstore(add(pTmp, 2784), mulmod(mload(pCh2_0), addmod(calldataload(pEval107), mulmod(mload(pCh2_0), addmod(calldataload(pEval127), mulmod(mload(pCh2_0), addmod(12, mulmod(mload(pCh2_0), addmod(calldataload(pEval134), mulmod(calldataload(pEval135), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2784), addmod(mload(pCh2_1), addmod(1000, mload(add(pTmp, 2784)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2816), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(calldataload(pEval120), mulmod(mload(pCh2_0), addmod(calldataload(pEval136), mulmod(mload(pCh2_0), mulmod(calldataload(pEval143), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2848), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(calldataload(pEval121), mulmod(mload(pCh2_0), addmod(calldataload(pEval137), mulmod(mload(pCh2_0), mulmod(calldataload(pEval140), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2880), mulmod(mload(add(pTmp, 2816)), mload(add(pTmp, 2848)), mload(0x60)))
                mstore(add(pTmp, 2912), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(calldataload(pEval122), mulmod(mload(pCh2_0), addmod(calldataload(pEval138), mulmod(mload(pCh2_0), mulmod(calldataload(pEval141), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2944), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(calldataload(pEval123), mulmod(mload(pCh2_0), addmod(calldataload(pEval139), mulmod(mload(pCh2_0), mulmod(calldataload(pEval142), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 448), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(mload(add(pTmp, 448)), mulmod(mload(pCh2_0), addmod(calldataload(pEval144), mulmod(mload(pCh2_0), mulmod(calldataload(pEval148), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 2976), mulmod(mload(add(pTmp, 2944)), mload(add(pTmp, 448)), mload(0x60)))
                mstore(add(pTmp, 480), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(mload(add(pTmp, 480)), mulmod(mload(pCh2_0), addmod(calldataload(pEval145), mulmod(mload(pCh2_0), mulmod(calldataload(pEval149), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 512), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(mload(add(pTmp, 512)), mulmod(mload(pCh2_0), addmod(calldataload(pEval146), mulmod(mload(pCh2_0), mulmod(calldataload(pEval150), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 544), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(mload(add(pTmp, 544)), mulmod(mload(pCh2_0), addmod(calldataload(pEval147), mulmod(mload(pCh2_0), mulmod(calldataload(pEval151), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3008), mulmod(mload(add(pTmp, 512)), mload(add(pTmp, 544)), mload(0x60)))
                mstore(add(pTmp, 3040), addmod(mload(pCh2_1), addmod(mulmod(mload(pCh2_0), addmod(mulmod(mload(add(pTmp, 288)), mload(pCh2_0), mload(0x60)), calldataload(pEval44), mload(0x60)), mload(0x60)), 500, mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3072), addmod(mload(pCh2_1), addmod(500, mulmod(mload(pCh2_0), addmod(mulmod(mload(add(pTmp, 576)), mload(pCh2_0), mload(0x60)), calldataload(pEval45), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3104), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(calldataload(pEval104), mulmod(mload(pCh2_0), addmod(calldataload(pEval108), mulmod(mload(pCh2_0), mulmod(calldataload(pEval116), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3136), mulmod(mload(add(pTmp, 3072)), mload(add(pTmp, 3104)), mload(0x60)))
                mstore(add(pTmp, 3168), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(calldataload(pEval120), mulmod(mload(pCh2_0), addmod(calldataload(pEval124), mulmod(mload(pCh2_0), mulmod(calldataload(pEval136), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3200), addmod(0, sub(mload(0x60), mload(add(pTmp, 1408))), mload(0x60)))
                mstore(add(pTmp, 3232), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(calldataload(pEval105), mulmod(mload(pCh2_0), addmod(calldataload(pEval109), mulmod(mload(pCh2_0), mulmod(calldataload(pEval117), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3264), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(calldataload(pEval121), mulmod(mload(pCh2_0), addmod(calldataload(pEval125), mulmod(mload(pCh2_0), mulmod(calldataload(pEval137), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3296), mulmod(mload(add(pTmp, 3232)), mload(add(pTmp, 3264)), mload(0x60)))
                mstore(add(pTmp, 3328), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(calldataload(pEval106), mulmod(mload(pCh2_0), addmod(calldataload(pEval110), mulmod(mload(pCh2_0), mulmod(calldataload(pEval118), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3360), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(calldataload(pEval122), mulmod(mload(pCh2_0), addmod(calldataload(pEval126), mulmod(mload(pCh2_0), mulmod(calldataload(pEval138), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3392), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(calldataload(pEval107), mulmod(mload(pCh2_0), addmod(calldataload(pEval111), mulmod(mload(pCh2_0), mulmod(calldataload(pEval119), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3424), mulmod(mload(add(pTmp, 3360)), mload(add(pTmp, 3392)), mload(0x60)))
                mstore(add(pTmp, 3456), addmod(mload(pCh2_1), addmod(1000, mulmod(mload(pCh2_0), addmod(calldataload(pEval123), mulmod(mload(pCh2_0), addmod(calldataload(pEval127), mulmod(mload(pCh2_0), mulmod(calldataload(pEval139), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3488), mulmod(mload(pCh2_0), addmod(mulmod(mload(pCh2_0), addmod(mulmod(mload(pCh2_0), addmod(mulmod(mload(pCh2_0), addmod(mulmod(mload(pCh2_0), calldataload(pEval63), mload(0x60)), calldataload(pEval62), mload(0x60)), mload(0x60)), calldataload(pEval61), mload(0x60)), mload(0x60)), calldataload(pEval60), mload(0x60)), mload(0x60)), calldataload(pEval59), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3488), addmod(mload(pCh2_1), addmod(1000, mload(add(pTmp, 3488)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3520), addmod(mload(pCh2_1), addmod(250, mulmod(mload(pCh2_0), addmod(calldataload(pEval59), mulmod(256, calldataload(pEval60), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3552), addmod(1, sub(mload(0x60), calldataload(pEval66)), mload(0x60)))
                mstore(add(pTmp, 3584), addmod(calldataload(pEval166), addmod(calldataload(pEval165), addmod(calldataload(pEval164), addmod(calldataload(pEval163), addmod(calldataload(pEval162), addmod(calldataload(pEval161), addmod(calldataload(pEval160), addmod(calldataload(pEval159), addmod(calldataload(pEval157), calldataload(pEval158), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3616), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval68), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3648), addmod(mload(pCh2_1), addmod(250, mulmod(calldataload(pEval69), mload(pCh2_0), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3584), addmod(mulmod(addmod(addmod(calldataload(pEval156), sub(mload(0x60), mulmod(calldataload(pEval0), mload(add(pTmp, 3552)), mload(0x60))), mload(0x60)), sub(mload(0x60), addmod(calldataload(pEval172), addmod(calldataload(pEval171), addmod(calldataload(pEval170), addmod(calldataload(pEval169), addmod(calldataload(pEval168), addmod(calldataload(pEval167), mload(add(pTmp, 3584)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60))), mload(0x60)), mulmod(mload(add(pTmp, 3616)), mload(add(pTmp, 3648)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(mload(add(pTmp, 1728)), mload(add(pTmp, 3648)), mload(0x60)), mulmod(mload(add(pTmp, 1728)), mload(add(pTmp, 3616)), mload(0x60)), mload(0x60))), mload(0x60)))
                mstore(add(pTmp, 3616), mulmod(calldataload(pEval174), mulmod(mulmod(addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval67), mulmod(mload(pCh2_0), calldataload(pEval65), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval68), mulmod(mload(pCh2_0), mulmod(calldataload(pEval65), 3793952369011177517951424454785176000433849974408744014172535497121832470999, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval69), mulmod(mload(pCh2_0), mulmod(calldataload(pEval65), 29260201042546974833203213796440688721049425934417030432187341694347311461130, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3616), addmod(mload(add(pTmp, 3616)), sub(mload(0x60), mulmod(mulmod(mulmod(addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval67), mulmod(mload(pCh2_0), calldataload(pEval2), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval68), mulmod(mload(pCh2_0), calldataload(pEval3), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval69), mulmod(mload(pCh2_0), calldataload(pEval4), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval70), mulmod(mload(pCh2_0), calldataload(pEval5), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60))), mload(0x60)))
                mstore(add(pTmp, 3648), mulmod(calldataload(pEval175), mulmod(mulmod(addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval70), mulmod(mload(pCh2_0), mulmod(calldataload(pEval65), 30087697416233164107364529847082617342382024227044140347550467692890124986659, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval71), mulmod(mload(pCh2_0), mulmod(calldataload(pEval65), 50007016967099397293092916471763530035790684642821601195394169310725916110291, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval72), mulmod(mload(pCh2_0), mulmod(calldataload(pEval65), 27153057483211730484975145092142082049750746716056827598870820011140481502624, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3648), addmod(mload(add(pTmp, 3648)), sub(mload(0x60), mulmod(mulmod(mulmod(calldataload(pEval174), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval71), mulmod(mload(pCh2_0), calldataload(pEval6), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval72), mulmod(mload(pCh2_0), calldataload(pEval7), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval73), mulmod(mload(pCh2_0), calldataload(pEval8), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60))), mload(0x60)))
                mstore(add(pTmp, 3680), mulmod(calldataload(pEval176), mulmod(mulmod(addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval73), mulmod(mload(pCh2_0), mulmod(calldataload(pEval65), 10702539897433481834547003544093270805576009760020429658622430844384109348913, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval74), mulmod(mload(pCh2_0), mulmod(calldataload(pEval65), 12176195809781855613695208773552147130199916160023471917144658464292859735274, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval75), mulmod(mload(pCh2_0), mulmod(calldataload(pEval65), 12552672605970388361686462179900995231586293367143297430905859820029428672484, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3680), addmod(mload(add(pTmp, 3680)), sub(mload(0x60), mulmod(mulmod(mulmod(calldataload(pEval175), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval74), mulmod(mload(pCh2_0), calldataload(pEval9), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval75), mulmod(mload(pCh2_0), calldataload(pEval10), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval76), mulmod(mload(pCh2_0), calldataload(pEval11), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60))), mload(0x60)))
                mstore(add(pTmp, 3712), mulmod(calldataload(pEval177), mulmod(mulmod(addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval76), mulmod(mload(pCh2_0), mulmod(calldataload(pEval65), 38073735771391685660271612721811627478333377833924006737162353494959395928667, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval77), mulmod(mload(pCh2_0), mulmod(calldataload(pEval65), 36620118791451565950727864279996106920314953076962308117803524938903381166735, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval78), mulmod(mload(pCh2_0), mulmod(calldataload(pEval65), 18015954186665115072659666081829439122456611308306881448642800645476281640935, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3712), addmod(mload(add(pTmp, 3712)), sub(mload(0x60), mulmod(mulmod(mulmod(calldataload(pEval176), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval77), mulmod(mload(pCh2_0), calldataload(pEval12), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval78), mulmod(mload(pCh2_0), calldataload(pEval13), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval79), mulmod(mload(pCh2_0), calldataload(pEval14), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60))), mload(0x60)))
                mstore(add(pTmp, 3744), mulmod(calldataload(pEval178), mulmod(mulmod(addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval79), mulmod(mload(pCh2_0), mulmod(calldataload(pEval65), 40740977045897249296635652577283353758309588958540321107606672549637870902567, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval80), mulmod(mload(pCh2_0), mulmod(calldataload(pEval65), 23278356133296798350095685423139677095835705906064513143090499284659433348478, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval81), mulmod(mload(pCh2_0), mulmod(calldataload(pEval65), 31884318182178995632909750553940164154092144154749982930983868568055796394554, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3744), addmod(mload(add(pTmp, 3744)), sub(mload(0x60), mulmod(mulmod(mulmod(calldataload(pEval177), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval80), mulmod(mload(pCh2_0), calldataload(pEval15), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval81), mulmod(mload(pCh2_0), calldataload(pEval16), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval82), mulmod(mload(pCh2_0), calldataload(pEval17), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60))), mload(0x60)))
                mstore(add(pTmp, 3776), mulmod(calldataload(pEval173), mulmod(mulmod(addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval82), mulmod(mload(pCh2_0), mulmod(calldataload(pEval65), 40754863122975467967382751199421978379317252114474407613451801215252569944030, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval83), mulmod(mload(pCh2_0), mulmod(calldataload(pEval65), 35467867254432749338948693785115265345487361292916574931622923478561995133861, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval84), mulmod(mload(pCh2_0), mulmod(calldataload(pEval65), 36741680714811980752440113688149434834793957992325159269126178976562188929264, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3776), addmod(mload(add(pTmp, 3776)), sub(mload(0x60), mulmod(calldataload(pEval180), mulmod(mulmod(calldataload(pEval178), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval83), mulmod(mload(pCh2_0), calldataload(pEval18), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mload(pCh2_1), addmod(1, mulmod(mload(pCh2_0), addmod(calldataload(pEval84), mulmod(mload(pCh2_0), calldataload(pEval19), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60))), mload(0x60)))
                mstore(add(pTmp, 3808), addmod(mulmod(mload(pStdVc), mulmod(calldataload(pEval25), addmod(addmod(addmod(addmod(mulmod(calldataload(pEval20), mulmod(calldataload(pEval67), calldataload(pEval68), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval67), calldataload(pEval21), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval68), calldataload(pEval22), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval23), calldataload(pEval69), mload(0x60)), mload(0x60)), calldataload(pEval24), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval25), addmod(calldataload(pEval24), addmod(addmod(addmod(mulmod(calldataload(pEval20), mulmod(calldataload(pEval70), calldataload(pEval71), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval21), calldataload(pEval70), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval22), calldataload(pEval71), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval23), calldataload(pEval72), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3808), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), mload(add(pTmp, 3808)), mload(0x60)), mulmod(calldataload(pEval25), addmod(calldataload(pEval24), addmod(addmod(addmod(mulmod(calldataload(pEval20), mulmod(calldataload(pEval73), calldataload(pEval74), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval21), calldataload(pEval73), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval22), calldataload(pEval74), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval23), calldataload(pEval75), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3808), mulmod(mload(pStdVc), addmod(mload(add(pTmp, 3808)), mulmod(calldataload(pEval25), addmod(calldataload(pEval24), addmod(addmod(addmod(mulmod(calldataload(pEval20), mulmod(calldataload(pEval76), calldataload(pEval77), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval21), calldataload(pEval76), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval22), calldataload(pEval77), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval23), calldataload(pEval78), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3808), mulmod(mload(pStdVc), addmod(mload(add(pTmp, 3808)), mulmod(calldataload(pEval25), addmod(calldataload(pEval24), addmod(addmod(addmod(mulmod(calldataload(pEval20), mulmod(calldataload(pEval79), calldataload(pEval80), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval21), calldataload(pEval79), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval22), calldataload(pEval80), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval23), calldataload(pEval81), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3808), mulmod(mload(pStdVc), addmod(mload(add(pTmp, 3808)), mulmod(calldataload(pEval25), addmod(calldataload(pEval24), addmod(addmod(addmod(mulmod(calldataload(pEval20), mulmod(calldataload(pEval82), calldataload(pEval83), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval21), calldataload(pEval82), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval22), calldataload(pEval83), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval23), calldataload(pEval84), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3808), mulmod(mload(pStdVc), addmod(mload(add(pTmp, 3808)), mulmod(calldataload(pEval26), addmod(calldataload(pEval67), sub(mload(0x60), addmod(addmod(addmod(addmod(mulmod(calldataload(pEval20), calldataload(pEval68), mload(0x60)), mulmod(calldataload(pEval21), calldataload(pEval69), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval22), calldataload(pEval70), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval23), calldataload(pEval71), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval24), calldataload(pEval72), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3808), mulmod(mload(pStdVc), addmod(mload(add(pTmp, 3808)), mulmod(calldataload(pEval26), addmod(calldataload(pEval73), sub(mload(0x60), addmod(addmod(addmod(addmod(mulmod(calldataload(pEval20), calldataload(pEval74), mload(0x60)), mulmod(calldataload(pEval21), calldataload(pEval75), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval22), calldataload(pEval76), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval23), calldataload(pEval77), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval24), calldataload(pEval78), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 3808), mulmod(mload(pStdVc), addmod(mload(add(pTmp, 3808)), mulmod(calldataload(pEval26), addmod(calldataload(pEval79), sub(mload(0x60), addmod(addmod(addmod(addmod(mulmod(calldataload(pEval20), calldataload(pEval80), mload(0x60)), mulmod(calldataload(pEval21), calldataload(pEval81), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval22), calldataload(pEval82), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval23), calldataload(pEval83), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval24), calldataload(pEval84), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 32), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 3808)), mload(add(pTmp, 64)), mload(0x60)), mload(0x60)), mload(add(pTmp, 128)), mload(0x60)), mload(0x60)), mload(add(pTmp, 160)), mload(0x60)), mload(0x60)), mload(add(pTmp, 224)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 0)), mulmod(mulmod(mload(add(pTmp, 32)), addmod(mload(add(pTmp, 32)), 4294967296, mload(0x60)), mload(0x60)), addmod(mload(add(pTmp, 32)), 8589934592, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 32), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), mload(add(pTmp, 32)), mload(0x60)), mulmod(mload(add(pTmp, 0)), mulmod(mload(add(pTmp, 384)), addmod(4294967296, mload(add(pTmp, 384)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 0)), mulmod(mulmod(mload(add(pTmp, 608)), addmod(4294967296, mload(add(pTmp, 608)), mload(0x60)), mload(0x60)), addmod(8589934592, mload(add(pTmp, 608)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 0)), mulmod(mload(add(pTmp, 704)), addmod(4294967296, mload(add(pTmp, 704)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 32)), mulmod(mulmod(mload(add(pTmp, 0)), calldataload(pEval152), mload(0x60)), addmod(1, sub(mload(0x60), calldataload(pEval152)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(mload(add(pTmp, 736)), addmod(calldataload(pEval182), sub(mload(0x60), calldataload(pEval85)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(calldataload(pEval27), mload(add(pTmp, 768)), mload(0x60)), mulmod(calldataload(pEval31), mload(add(pTmp, 768)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(mload(add(pTmp, 736)), addmod(calldataload(pEval183), sub(mload(0x60), calldataload(pEval86)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(calldataload(pEval28), mload(add(pTmp, 800)), mload(0x60)), mulmod(calldataload(pEval32), mload(add(pTmp, 800)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(mload(add(pTmp, 736)), addmod(calldataload(pEval184), sub(mload(0x60), calldataload(pEval87)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(calldataload(pEval29), mload(add(pTmp, 832)), mload(0x60)), mulmod(calldataload(pEval33), mload(add(pTmp, 832)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), mload(add(pTmp, 0)), mload(0x60)), addmod(mulmod(mload(add(pTmp, 736)), addmod(calldataload(pEval185), sub(mload(0x60), calldataload(pEval88)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(calldataload(pEval30), mload(add(pTmp, 864)), mload(0x60)), mulmod(calldataload(pEval34), mload(add(pTmp, 864)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(mload(add(pTmp, 736)), addmod(calldataload(pEval186), sub(mload(0x60), calldataload(pEval89)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(calldataload(pEval27), mload(add(pTmp, 928)), mload(0x60)), mulmod(calldataload(pEval34), mload(add(pTmp, 928)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(mload(add(pTmp, 736)), addmod(calldataload(pEval187), sub(mload(0x60), calldataload(pEval90)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(calldataload(pEval28), mload(add(pTmp, 960)), mload(0x60)), mulmod(calldataload(pEval31), mload(add(pTmp, 960)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 0)), addmod(mulmod(mload(add(pTmp, 736)), addmod(calldataload(pEval188), sub(mload(0x60), calldataload(pEval91)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(calldataload(pEval29), mload(add(pTmp, 992)), mload(0x60)), mulmod(calldataload(pEval32), mload(add(pTmp, 992)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(mload(add(pTmp, 736)), addmod(calldataload(pEval189), sub(mload(0x60), calldataload(pEval92)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(calldataload(pEval30), mload(add(pTmp, 896)), mload(0x60)), mulmod(calldataload(pEval33), mload(add(pTmp, 896)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(mload(add(pTmp, 736)), addmod(calldataload(pEval190), sub(mload(0x60), calldataload(pEval93)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(calldataload(pEval27), mload(add(pTmp, 1024)), mload(0x60)), mulmod(calldataload(pEval33), mload(add(pTmp, 1024)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 0)), addmod(mulmod(mload(add(pTmp, 736)), addmod(calldataload(pEval191), sub(mload(0x60), calldataload(pEval94)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(calldataload(pEval28), mload(add(pTmp, 1056)), mload(0x60)), mulmod(calldataload(pEval34), mload(add(pTmp, 1056)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(mload(add(pTmp, 736)), addmod(calldataload(pEval192), sub(mload(0x60), calldataload(pEval95)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(calldataload(pEval29), mload(add(pTmp, 1088)), mload(0x60)), mulmod(calldataload(pEval31), mload(add(pTmp, 1088)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(mload(add(pTmp, 736)), addmod(calldataload(pEval193), sub(mload(0x60), calldataload(pEval96)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(calldataload(pEval30), mload(add(pTmp, 640)), mload(0x60)), mulmod(calldataload(pEval32), mload(add(pTmp, 640)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 0)), addmod(mulmod(mload(add(pTmp, 736)), addmod(calldataload(pEval194), sub(mload(0x60), calldataload(pEval97)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(calldataload(pEval27), mload(add(pTmp, 1120)), mload(0x60)), mulmod(calldataload(pEval32), mload(add(pTmp, 1120)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(mload(add(pTmp, 736)), addmod(calldataload(pEval195), sub(mload(0x60), calldataload(pEval98)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(calldataload(pEval28), mload(add(pTmp, 1152)), mload(0x60)), mulmod(calldataload(pEval33), mload(add(pTmp, 1152)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(mload(add(pTmp, 736)), addmod(calldataload(pEval196), sub(mload(0x60), calldataload(pEval99)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(calldataload(pEval29), mload(add(pTmp, 1184)), mload(0x60)), mulmod(calldataload(pEval34), mload(add(pTmp, 1184)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 0)), addmod(mulmod(mload(add(pTmp, 736)), addmod(calldataload(pEval197), sub(mload(0x60), calldataload(pEval100)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(calldataload(pEval30), mload(add(pTmp, 672)), mload(0x60)), mulmod(calldataload(pEval31), mload(add(pTmp, 672)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval39), addmod(addmod(addmod(mulmod(calldataload(pEval67), mload(add(pTmp, 1216)), mload(0x60)), mulmod(calldataload(pEval68), calldataload(pEval69), mload(0x60)), mload(0x60)), sub(mload(0x60), mload(add(pTmp, 288))), mload(0x60)), sub(mload(0x60), mload(add(pTmp, 1248))), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval40), addmod(mload(add(pTmp, 1280)), sub(mload(0x60), mload(add(pTmp, 1248))), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 0)), mulmod(mload(add(pTmp, 1280)), calldataload(pEval41), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval41), addmod(calldataload(pEval68), sub(mload(0x60), mload(add(pTmp, 576))), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(addmod(calldataload(pEval39), calldataload(pEval40), mload(0x60)), mulmod(mload(add(pTmp, 288)), addmod(mulmod(addmod(mload(add(pTmp, 576)), sub(mload(0x60), 4294967295), mload(0x60)), calldataload(pEval153), mload(0x60)), sub(mload(0x60), 1), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 1216)), mulmod(calldataload(pEval69), calldataload(pEval36), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 0)), mulmod(mload(add(pTmp, 1312)), addmod(calldataload(pEval85), sub(mload(0x60), 1779033703), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval37), addmod(calldataload(pEval85), sub(mload(0x60), calldataload(pEval70)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 1312)), addmod(calldataload(pEval86), sub(mload(0x60), 3144134277), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval37), addmod(calldataload(pEval86), sub(mload(0x60), calldataload(pEval71)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), mload(add(pTmp, 0)), mload(0x60)), mulmod(mload(add(pTmp, 1312)), addmod(calldataload(pEval87), sub(mload(0x60), 1013904242), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval37), addmod(calldataload(pEval87), sub(mload(0x60), calldataload(pEval72)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 1312)), addmod(calldataload(pEval88), sub(mload(0x60), 2773480762), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval37), addmod(calldataload(pEval88), sub(mload(0x60), calldataload(pEval73)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), mload(add(pTmp, 0)), mload(0x60)), mulmod(mload(add(pTmp, 1312)), addmod(calldataload(pEval89), sub(mload(0x60), 1359893119), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval37), addmod(calldataload(pEval89), sub(mload(0x60), calldataload(pEval74)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 1312)), addmod(calldataload(pEval90), sub(mload(0x60), 2600822924), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval37), addmod(calldataload(pEval90), sub(mload(0x60), calldataload(pEval75)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), mload(add(pTmp, 0)), mload(0x60)), mulmod(mload(add(pTmp, 1312)), addmod(calldataload(pEval91), sub(mload(0x60), 528734635), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval37), addmod(calldataload(pEval91), sub(mload(0x60), calldataload(pEval76)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 1312)), addmod(calldataload(pEval92), sub(mload(0x60), 1541459225), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval37), addmod(calldataload(pEval92), sub(mload(0x60), calldataload(pEval77)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), mload(add(pTmp, 0)), mload(0x60)), mulmod(mload(add(pTmp, 1344)), addmod(calldataload(pEval93), sub(mload(0x60), 1779033703), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 1344)), addmod(calldataload(pEval94), sub(mload(0x60), 3144134277), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 1344)), addmod(calldataload(pEval95), sub(mload(0x60), 1013904242), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 1344)), addmod(calldataload(pEval96), sub(mload(0x60), 2773480762), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), mload(add(pTmp, 0)), mload(0x60)), mulmod(calldataload(pEval98), mload(add(pTmp, 1344)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 1344)), addmod(calldataload(pEval100), sub(mload(0x60), calldataload(pEval43)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval97), calldataload(pEval36), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval36), addmod(calldataload(pEval99), sub(mload(0x60), 64), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 0)), mulmod(mload(add(pTmp, 1376)), addmod(calldataload(pEval97), sub(mload(0x60), calldataload(pEval79)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 1376)), addmod(calldataload(pEval99), sub(mload(0x60), calldataload(pEval78)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval109), calldataload(pEval42), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval110), calldataload(pEval42), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), mload(add(pTmp, 0)), mload(0x60)), mulmod(calldataload(pEval111), calldataload(pEval42), mload(0x60)), mload(0x60)), mload(0x60)), mload(add(pTmp, 96)), mload(0x60)), mload(0x60)), addmod(mulmod(mload(add(pTmp, 192)), mload(add(pTmp, 1408)), mload(0x60)), sub(mload(0x60), addmod(addmod(addmod(addmod(mulmod(calldataload(pEval93), calldataload(pEval47), mload(0x60)), mulmod(calldataload(pEval95), calldataload(pEval48), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval97), calldataload(pEval49), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval99), calldataload(pEval50), mload(0x60)), mload(0x60)), addmod(mulmod(calldataload(pEval69), calldataload(pEval56), mload(0x60)), calldataload(pEval57), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), mload(add(pTmp, 352)), mload(0x60)))
                mstore(add(pTmp, 0), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), mload(add(pTmp, 0)), mload(0x60)), addmod(mulmod(mload(add(pTmp, 320)), mload(add(pTmp, 1408)), mload(0x60)), sub(mload(0x60), addmod(addmod(addmod(addmod(mulmod(calldataload(pEval94), calldataload(pEval47), mload(0x60)), mulmod(calldataload(pEval96), calldataload(pEval48), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval98), calldataload(pEval49), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval100), calldataload(pEval50), mload(0x60)), mload(0x60)), addmod(mulmod(calldataload(pEval70), calldataload(pEval56), mload(0x60)), calldataload(pEval58), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 1440)), mload(add(pTmp, 1472)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), mload(add(pTmp, 0)), mload(0x60)), mulmod(mload(add(pTmp, 1440)), addmod(calldataload(pEval68), sub(mload(0x60), mload(add(pTmp, 416))), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval55), addmod(addmod(mload(add(pTmp, 1472)), sub(mload(0x60), mulmod(4294967296, mload(add(pTmp, 416)), mload(0x60))), mload(0x60)), mulmod(calldataload(pEval68), 18446744069414584321, mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 1504)), mload(add(pTmp, 1536)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 1504)), mload(add(pTmp, 1568)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), mload(add(pTmp, 0)), mload(0x60)), mulmod(mload(add(pTmp, 1504)), addmod(mulmod(mload(add(pTmp, 256)), calldataload(pEval153), mload(0x60)), sub(mload(0x60), 1), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval179), mulmod(mload(add(pTmp, 256)), addmod(mulmod(calldataload(pEval153), mload(add(pTmp, 1568)), mload(0x60)), sub(mload(0x60), 1), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval64), addmod(calldataload(pEval67), sub(mload(0x60), calldataload(pPublic)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 0)), addmod(mulmod(calldataload(pEval157), mulmod(mload(add(pTmp, 1664)), mload(add(pTmp, 1696)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(mload(add(pTmp, 1696)), addmod(mulmod(mload(add(pTmp, 1632)), mload(add(pTmp, 1728)), mload(0x60)), mulmod(mload(add(pTmp, 1600)), mload(add(pTmp, 1728)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 1664)), mload(add(pTmp, 1728)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(calldataload(pEval158), mulmod(mload(add(pTmp, 1824)), mload(add(pTmp, 1856)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(mload(add(pTmp, 1856)), addmod(mulmod(mload(add(pTmp, 1728)), mload(add(pTmp, 1792)), mload(0x60)), mulmod(mload(add(pTmp, 1728)), mload(add(pTmp, 1760)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 1728)), mload(add(pTmp, 1824)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 0)), addmod(mulmod(calldataload(pEval159), mulmod(mload(add(pTmp, 1952)), mload(add(pTmp, 1984)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(mload(add(pTmp, 1984)), addmod(mulmod(mload(add(pTmp, 1728)), mload(add(pTmp, 1920)), mload(0x60)), mulmod(mload(add(pTmp, 1728)), mload(add(pTmp, 1888)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 1728)), mload(add(pTmp, 1952)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(calldataload(pEval160), mulmod(mload(add(pTmp, 2080)), mload(add(pTmp, 2112)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(mload(add(pTmp, 2112)), addmod(mulmod(mload(add(pTmp, 1728)), mload(add(pTmp, 2048)), mload(0x60)), mulmod(mload(add(pTmp, 1728)), mload(add(pTmp, 2016)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 1728)), mload(add(pTmp, 2080)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 0)), addmod(mulmod(calldataload(pEval161), mulmod(mload(add(pTmp, 2208)), mload(add(pTmp, 2240)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(mload(add(pTmp, 2240)), addmod(mulmod(mload(add(pTmp, 1728)), mload(add(pTmp, 2176)), mload(0x60)), mulmod(mload(add(pTmp, 2144)), mload(add(pTmp, 2272)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 2208)), mload(add(pTmp, 2272)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(calldataload(pEval162), mulmod(mload(add(pTmp, 2368)), mload(add(pTmp, 2400)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(mload(add(pTmp, 2400)), addmod(mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 2336)), mload(0x60)), mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 2304)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 2368)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 0)), addmod(mulmod(calldataload(pEval163), mulmod(mload(add(pTmp, 2496)), mload(add(pTmp, 2528)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(mload(add(pTmp, 2528)), addmod(mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 2464)), mload(0x60)), mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 2432)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 2496)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(calldataload(pEval164), mulmod(mload(add(pTmp, 2624)), mload(add(pTmp, 2656)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(mload(add(pTmp, 2656)), addmod(mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 2592)), mload(0x60)), mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 2560)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 2624)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 0)), addmod(mulmod(calldataload(pEval165), mulmod(mload(add(pTmp, 2752)), mload(add(pTmp, 2784)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(mload(add(pTmp, 2784)), addmod(mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 2720)), mload(0x60)), mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 2688)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 2752)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(calldataload(pEval166), mulmod(mload(add(pTmp, 2880)), mload(add(pTmp, 2912)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(mload(add(pTmp, 2912)), addmod(mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 2848)), mload(0x60)), mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 2816)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 2880)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 0)), addmod(mulmod(calldataload(pEval167), mulmod(mload(add(pTmp, 2976)), mload(add(pTmp, 480)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(mload(add(pTmp, 480)), addmod(mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 448)), mload(0x60)), mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 2944)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 2976)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(calldataload(pEval168), mulmod(mload(add(pTmp, 3008)), mload(add(pTmp, 3040)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(mload(add(pTmp, 3040)), addmod(mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 544)), mload(0x60)), mulmod(mload(add(pTmp, 2272)), mload(add(pTmp, 512)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 3008)), calldataload(pEval46), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 0)), addmod(mulmod(calldataload(pEval169), mulmod(mload(add(pTmp, 3136)), mload(add(pTmp, 3168)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(mload(add(pTmp, 3168)), addmod(mulmod(calldataload(pEval46), mload(add(pTmp, 3104)), mload(0x60)), mulmod(mload(add(pTmp, 3072)), mload(add(pTmp, 3200)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 3136)), mload(add(pTmp, 3200)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(calldataload(pEval170), mulmod(mload(add(pTmp, 3296)), mload(add(pTmp, 3328)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(mload(add(pTmp, 3328)), addmod(mulmod(mload(add(pTmp, 3200)), mload(add(pTmp, 3264)), mload(0x60)), mulmod(mload(add(pTmp, 3200)), mload(add(pTmp, 3232)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 3200)), mload(add(pTmp, 3296)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 0)), addmod(mulmod(calldataload(pEval171), mulmod(mload(add(pTmp, 3424)), mload(add(pTmp, 3456)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(mload(add(pTmp, 3456)), addmod(mulmod(mload(add(pTmp, 3200)), mload(add(pTmp, 3392)), mload(0x60)), mulmod(mload(add(pTmp, 3200)), mload(add(pTmp, 3360)), mload(0x60)), mload(0x60)), mload(0x60)), mulmod(mload(add(pTmp, 3200)), mload(add(pTmp, 3424)), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(mulmod(calldataload(pEval172), mulmod(mload(add(pTmp, 3488)), mload(add(pTmp, 3520)), mload(0x60)), mload(0x60)), sub(mload(0x60), addmod(mulmod(mload(add(pTmp, 3520)), calldataload(pEval154), mload(0x60)), mulmod(mload(add(pTmp, 3488)), calldataload(pEval155), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(add(pTmp, 0), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 0)), mload(add(pTmp, 3584)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval181), addmod(0, sub(mload(0x60), calldataload(pEval156)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)), mload(add(pTmp, 3616)), mload(0x60)), mload(0x60)), mload(add(pTmp, 3648)), mload(0x60)), mload(0x60)), mload(add(pTmp, 3680)), mload(0x60)))
                mstore(add(pTmp, 0), mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), addmod(mulmod(mload(pStdVc), mload(add(pTmp, 0)), mload(0x60)), mload(add(pTmp, 3712)), mload(0x60)), mload(0x60)), mload(add(pTmp, 3744)), mload(0x60)), mload(0x60)), mload(add(pTmp, 3776)), mload(0x60)), mload(0x60)), mulmod(calldataload(pEval181), addmod(1, sub(mload(0x60), calldataload(pEval173)), mload(0x60)), mload(0x60)), mload(0x60)), mload(0x60)))
                mstore(pQ, mulmod(addmod(mulmod(mload(pStdVc), addmod(mload(add(pTmp, 0)), addmod(calldataload(pEval179), sub(mload(0x60), mulmod(calldataload(pEval55), mload(add(pTmp, 1536)), mload(0x60))), mload(0x60)), mload(0x60)), mload(0x60)), addmod(calldataload(pEval180), sub(mload(0x60), addmod(calldataload(pEval66), mulmod(mload(add(pTmp, 3552)), calldataload(pEval1), mload(0x60)), mload(0x60))), mload(0x60)), mload(0x60)), mload(pZi0), mload(0x60)))
            }

            // STEP 6 (verify.js); shplonk.js, computeRoots: the roots T_i of every f_i are, for each
            // offset s, the k-th roots of z_s = xi·w_N^s; the verifier needs only the z_s and y^k
            // (computeInversions, computeR), never the roots.
            function computeZ() {
                let xiSeed := mload(pXiSeed)
                // shplonk.js, checkOpening: xiSeed is not zero.
                if iszero(xiSeed) {
                    fail()
                }
                let xi := mload(pXi)
                let y := mload(pY)
                mstore(pYk1, y)
                mstore(pYk2, powMod(y, 2))
                mstore(pYk11, powMod(y, 11))
                mstore(pYk12, powMod(y, 12))
                mstore(pYk16, powMod(y, 16))
                mstore(pYk19, powMod(y, 19))
                mstore(pYk22, powMod(y, 22))
                mstore(pYk32, powMod(y, 32))
                // k = 32, offsets [0]
                mstore(pZ0, xi)
                // k = 1, offsets [0, 1]
                mstore(pZ1, xi)
                mstore(add(pZ1, 32), mulmod(xi, 37115000097562964541269718788523040559386243094666416358585267518228781043101, mload(0x60)))
                // k = 19, offsets [0]
                mstore(pZ2, xi)
                // k = 22, offsets [0]
                mstore(pZ3, xi)
                // k = 16, offsets [0, 1]
                mstore(pZ4, xi)
                mstore(add(pZ4, 32), mulmod(xi, 37115000097562964541269718788523040559386243094666416358585267518228781043101, mload(0x60)))
                // k = 2, offsets [-1, 0]
                mstore(pZ5, mulmod(xi, 2539084851975063594476941467929750513337361026786505043045583573333246773562, mload(0x60)))
                mstore(add(pZ5, 32), xi)
                // k = 11, offsets [0]
                mstore(pZ6, xi)
                // k = 12, offsets [0]
                mstore(pZ7, xi)
                // k = 1, offsets [0]
                mstore(pZ8, xi)
            }

            // shplonk.js, isValidInverse: inv·A·B = 1, with invB = inv·A.
            function checkInv(invB, b) {
                if iszero(eq(mulmod(invB, b, mload(0x60)), 1)) {
                    fail()
                }
            }

            // The inverses of the len values from pVals, given acc, the inverse of their product:
            // snarkjs's inverseArray without its check, which computeInversions makes.
            function batchInverse(pVals, len, acc) {
                let pAux := mload(0x40)
                let p := mload(pVals)
                mstore(pAux, p)
                for { let i := 1 } lt(i, len) { i := add(i, 1) } {
                    p := mulmod(p, mload(add(pVals, mul(i, 32))), mload(0x60))
                    mstore(add(pAux, mul(i, 32)), p)
                }
                for { let i := sub(len, 1) } gt(i, 0) { i := sub(i, 1) } {
                    let pV := add(pVals, mul(i, 32))
                    let v := mload(pV)
                    mstore(pV, mulmod(acc, mload(add(pAux, mul(sub(i, 1), 32))), mload(0x60)))
                    acc := mulmod(acc, v, mload(0x60))
                }
                mstore(pVals, acc)
            }

            // STEP 6 (verify.js): shplonk.js, computeZerofiers and computeInverseDenominators, and
            // isValidInverse. The proof's inv inverts A·B: A = prod_i Z_{T_i}(y), i ≥ 1, with
            // Z_T(y) = prod_s (y^k - z_s), and B the product of every f_i's Lagrange denominators,
            // which has the closed form G·xi^E·prod_i Z_{T_i}(y) (solidity.rs, Context::new): the check
            // inv·A·B = 1 is the JS's. Then 1/A = inv·B gives each 1/Z_{T_i}(y) and, for the sets of
            // several offsets, (1/B)·G·prod_i Z_{T_i}(y) = xi^(-E) gives their CRT factors.
            function computeInversions() {
                let d
                // k = 32, offsets [0]
                d := 1
                d := mulmod(d, addmod(mload(pYk32), sub(mload(0x60), mload(pZ0)), mload(0x60)), mload(0x60))
                // shplonk.js, verifyOpening: y is not a root of an f_i (inv·A·B = 1 checks it too).
                if iszero(d) {
                    fail()
                }
                mstore(pZt0, d)
                // k = 1, offsets [0, 1]
                d := 1
                d := mulmod(d, addmod(mload(pYk1), sub(mload(0x60), mload(pZ1)), mload(0x60)), mload(0x60))
                d := mulmod(d, addmod(mload(pYk1), sub(mload(0x60), mload(add(pZ1, 32))), mload(0x60)), mload(0x60))
                // shplonk.js, verifyOpening: y is not a root of an f_i (inv·A·B = 1 checks it too).
                if iszero(d) {
                    fail()
                }
                mstore(pZt1, d)
                // k = 19, offsets [0]
                d := 1
                d := mulmod(d, addmod(mload(pYk19), sub(mload(0x60), mload(pZ2)), mload(0x60)), mload(0x60))
                // shplonk.js, verifyOpening: y is not a root of an f_i (inv·A·B = 1 checks it too).
                if iszero(d) {
                    fail()
                }
                mstore(pZt2, d)
                // k = 22, offsets [0]
                d := 1
                d := mulmod(d, addmod(mload(pYk22), sub(mload(0x60), mload(pZ3)), mload(0x60)), mload(0x60))
                // shplonk.js, verifyOpening: y is not a root of an f_i (inv·A·B = 1 checks it too).
                if iszero(d) {
                    fail()
                }
                mstore(pZt3, d)
                // k = 16, offsets [0, 1]
                d := 1
                d := mulmod(d, addmod(mload(pYk16), sub(mload(0x60), mload(pZ4)), mload(0x60)), mload(0x60))
                d := mulmod(d, addmod(mload(pYk16), sub(mload(0x60), mload(add(pZ4, 32))), mload(0x60)), mload(0x60))
                // shplonk.js, verifyOpening: y is not a root of an f_i (inv·A·B = 1 checks it too).
                if iszero(d) {
                    fail()
                }
                mstore(pZt4, d)
                // k = 2, offsets [-1, 0]
                d := 1
                d := mulmod(d, addmod(mload(pYk2), sub(mload(0x60), mload(pZ5)), mload(0x60)), mload(0x60))
                d := mulmod(d, addmod(mload(pYk2), sub(mload(0x60), mload(add(pZ5, 32))), mload(0x60)), mload(0x60))
                // shplonk.js, verifyOpening: y is not a root of an f_i (inv·A·B = 1 checks it too).
                if iszero(d) {
                    fail()
                }
                mstore(pZt5, d)
                // k = 11, offsets [0]
                d := 1
                d := mulmod(d, addmod(mload(pYk11), sub(mload(0x60), mload(pZ6)), mload(0x60)), mload(0x60))
                // shplonk.js, verifyOpening: y is not a root of an f_i (inv·A·B = 1 checks it too).
                if iszero(d) {
                    fail()
                }
                mstore(pZt6, d)
                // k = 12, offsets [0]
                d := 1
                d := mulmod(d, addmod(mload(pYk12), sub(mload(0x60), mload(pZ7)), mload(0x60)), mload(0x60))
                // shplonk.js, verifyOpening: y is not a root of an f_i (inv·A·B = 1 checks it too).
                if iszero(d) {
                    fail()
                }
                mstore(pZt7, d)
                // k = 1, offsets [0]
                d := 1
                d := mulmod(d, addmod(mload(pYk1), sub(mload(0x60), mload(pZ8)), mload(0x60)), mload(0x60))
                // shplonk.js, verifyOpening: y is not a root of an f_i (inv·A·B = 1 checks it too).
                if iszero(d) {
                    fail()
                }
                mstore(pZt8, d)
                let a := 1
                d := mload(pZt0)
                mstore(pInvZt1, d)
                a := mulmod(a, d, mload(0x60))
                d := mload(pZt1)
                mstore(pInvZt2, d)
                a := mulmod(a, d, mload(0x60))
                d := mload(pZt2)
                mstore(pInvZt3, d)
                a := mulmod(a, d, mload(0x60))
                d := mload(pZt3)
                mstore(pInvZt4, d)
                a := mulmod(a, d, mload(0x60))
                d := mload(pZt0)
                mstore(pInvZt5, d)
                a := mulmod(a, d, mload(0x60))
                d := mload(pZt4)
                mstore(pInvZt6, d)
                a := mulmod(a, d, mload(0x60))
                d := mload(pZt5)
                mstore(pInvZt7, d)
                a := mulmod(a, d, mload(0x60))
                d := mload(pZt6)
                mstore(pInvZt8, d)
                a := mulmod(a, d, mload(0x60))
                d := mload(pZt7)
                mstore(pInvZt9, d)
                a := mulmod(a, d, mload(0x60))
                d := mload(pZt8)
                mstore(pInvZt10, d)
                a := mulmod(a, d, mload(0x60))
                let zts := mulmod(a, mload(pZt0), mload(0x60))
                let b := mulmod(zts, mulmod(892472561847192429113642246415136108619119345660487081739064023805317589733, powMod(mload(pXi), 223), mload(0x60)), mload(0x60))
                let invB := mulmod(calldataload(pInv), a, mload(0x60))
                checkInv(invB, b)
                batchInverse(pInvZt1, 10, mulmod(calldataload(pInv), b, mload(0x60)))
                let xiNegE := mulmod(invB, mulmod(892472561847192429113642246415136108619119345660487081739064023805317589733, zts, mload(0x60)), mload(0x60))
                mstore(pXiNeg1, mulmod(xiNegE, powMod(mload(pXi), 222), mload(0x60)))
                // k = 1, offsets [0, 1]: L_s = prod_{s' != s} (y^k - z_s')/(z_s - z_s')
                d := mulmod(43369463553473205967245814366903294339147681614450751256981521831030203618669, mload(pXiNeg1), mload(0x60))
                d := mulmod(d, addmod(mload(pYk1), sub(mload(0x60), mload(add(pZ1, 32))), mload(0x60)), mload(0x60))
                mstore(pL1, d)
                d := mulmod(9066411621652984512201926141282671498542870886076886565622136868908377565844, mload(pXiNeg1), mload(0x60))
                d := mulmod(d, addmod(mload(pYk1), sub(mload(0x60), mload(pZ1)), mload(0x60)), mload(0x60))
                mstore(add(pL1, 32), d)
                // k = 16, offsets [0, 1]: L_s = prod_{s' != s} (y^k - z_s')/(z_s - z_s')
                d := mulmod(43369463553473205967245814366903294339147681614450751256981521831030203618669, mload(pXiNeg1), mload(0x60))
                d := mulmod(d, addmod(mload(pYk16), sub(mload(0x60), mload(add(pZ4, 32))), mload(0x60)), mload(0x60))
                mstore(pL4, d)
                d := mulmod(9066411621652984512201926141282671498542870886076886565622136868908377565844, mload(pXiNeg1), mload(0x60))
                d := mulmod(d, addmod(mload(pYk16), sub(mload(0x60), mload(pZ4)), mload(0x60)), mload(0x60))
                mstore(add(pL4, 32), d)
                // k = 2, offsets [-1, 0]: L_s = prod_{s' != s} (y^k - z_s')/(z_s - z_s')
                d := mulmod(43369463553473205967245814366903294339147681614450751256981521831030203618668, mload(pXiNeg1), mload(0x60))
                d := mulmod(d, addmod(mload(pYk2), sub(mload(0x60), mload(add(pZ5, 32))), mload(0x60)), mload(0x60))
                mstore(pL5, d)
                d := mulmod(9066411621652984512201926141282671498542870886076886565622136868908377565845, mload(pXiNeg1), mload(0x60))
                d := mulmod(d, addmod(mload(pYk2), sub(mload(0x60), mload(pZ5)), mload(0x60)), mload(0x60))
                mstore(add(pL5, 32), d)
            }

            // STEP 7 (verify.js, openingEvaluations; shplonk.js, computeR): r_i(y), the polynomial of
            // degree < k·t that f_i is on its roots, at y. On the roots of an offset s, X^k = z_s and
            // f_i(X) = R_s(X) = sum_j p_j(xi·w^s)·X^j, of degree < k: with one offset r_i = R_s, and
            // with several the CRT, r_i = sum_s R_s·L_s. p_j(xi·w^s) are the proof's evaluations and,
            // for Q's f, Q(xi) computed or the proof's Q_i(xi) if Q is split.
            function computeR() {
                let y := mload(pY)
                let v
                // f0: stage 0, k = 32, offsets [0]
                v := calldataload(pEval34)
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval35), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval36), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval37), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval38), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval39), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval40), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval41), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval42), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval43), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval44), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval45), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval46), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval47), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval48), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval49), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval50), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval51), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval52), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval53), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval54), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval55), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval56), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval57), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval58), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval59), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval60), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval61), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval62), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval63), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval64), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval65), mload(0x60))
                mstore(pR0, v)
                // f1: stage 0, k = 32, offsets [0]
                v := calldataload(pEval2)
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval3), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval4), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval5), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval6), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval7), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval8), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval9), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval10), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval11), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval12), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval13), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval14), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval15), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval16), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval17), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval18), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval19), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval20), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval21), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval22), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval23), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval24), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval25), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval26), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval27), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval28), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval29), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval30), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval31), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval32), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval33), mload(0x60))
                mstore(pR1, v)
                // f2: stage 0, k = 1, offsets [0, 1]
                {
                    let acc := 0
                    v := calldataload(pEval66)
                    acc := addmod(acc, mulmod(v, mload(pL1), mload(0x60)), mload(0x60))
                    v := calldataload(pEval181)
                    acc := addmod(acc, mulmod(v, mload(add(pL1, 32)), mload(0x60)), mload(0x60))
                    mstore(pR2, acc)
                }
                // f3: stage 1, k = 19, offsets [0]
                v := calldataload(pEval137)
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval138), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval139), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval140), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval141), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval142), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval143), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval144), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval145), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval146), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval147), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval148), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval149), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval150), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval151), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval152), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval153), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval154), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval155), mload(0x60))
                mstore(pR3, v)
                // f4: stage 1, k = 22, offsets [0]
                v := calldataload(pEval115)
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval116), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval117), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval118), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval119), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval120), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval121), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval122), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval123), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval124), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval125), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval126), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval127), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval128), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval129), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval130), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval131), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval132), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval133), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval134), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval135), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval136), mload(0x60))
                mstore(pR4, v)
                // f5: stage 1, k = 32, offsets [0]
                v := calldataload(pEval67)
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval68), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval69), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval70), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval71), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval72), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval73), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval74), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval75), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval76), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval77), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval78), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval79), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval80), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval81), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval82), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval83), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval84), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval101), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval102), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval103), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval104), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval105), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval106), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval107), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval108), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval109), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval110), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval111), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval112), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval113), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval114), mload(0x60))
                mstore(pR5, v)
                // f6: stage 1, k = 16, offsets [0, 1]
                {
                    let acc := 0
                    v := calldataload(pEval85)
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval86), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval87), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval88), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval89), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval90), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval91), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval92), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval93), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval94), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval95), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval96), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval97), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval98), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval99), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval100), mload(0x60))
                    acc := addmod(acc, mulmod(v, mload(pL4), mload(0x60)), mload(0x60))
                    v := calldataload(pEval182)
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval183), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval184), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval185), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval186), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval187), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval188), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval189), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval190), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval191), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval192), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval193), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval194), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval195), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval196), mload(0x60))
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval197), mload(0x60))
                    acc := addmod(acc, mulmod(v, mload(add(pL4, 32)), mload(0x60)), mload(0x60))
                    mstore(pR6, acc)
                }
                // f7: stage 2, k = 2, offsets [-1, 0]
                {
                    let acc := 0
                    v := calldataload(pEval0)
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval1), mload(0x60))
                    acc := addmod(acc, mulmod(v, mload(pL5), mload(0x60)), mload(0x60))
                    v := calldataload(pEval156)
                    v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval173), mload(0x60))
                    acc := addmod(acc, mulmod(v, mload(add(pL5, 32)), mload(0x60)), mload(0x60))
                    mstore(pR7, acc)
                }
                // f8: stage 2, k = 11, offsets [0]
                v := calldataload(pEval169)
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval170), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval171), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval172), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval174), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval175), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval176), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval177), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval178), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval179), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval180), mload(0x60))
                mstore(pR8, v)
                // f9: stage 2, k = 12, offsets [0]
                v := calldataload(pEval157)
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval158), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval159), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval160), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval161), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval162), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval163), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval164), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval165), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval166), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval167), mload(0x60))
                v := addmod(mulmod(v, y, mload(0x60)), calldataload(pEval168), mload(0x60))
                mstore(pR9, v)
                // f10: stage 3, k = 1, offsets [0]
                v := mload(pQ)
                mstore(pR10, v)
            }

            // The terms of computeP's sum P = sum_i s_i·[P_i]: setC and setK start it with a point
            // of the calldata or a constant one, addC and addK add s·[P], and sumP leaves P at pP.
            // The point x‖y of the calldata at pC, 48 bytes each, as EIP-2537's 128 bytes at m.
            function g1FromCalldata(m, pC) {
                mstore(m, 0)
                calldatacopy(add(m, 16), pC, 48)
                mstore(add(m, 64), 0)
                calldatacopy(add(m, 80), add(pC, 48), 48)
            }

            function store4(m, a, b, c, d) {
                mstore(m, a)
                mstore(add(m, 32), b)
                mstore(add(m, 64), c)
                mstore(add(m, 96), d)
            }

            // The terms are the pairs of one G1MSM (0x0c), a point and its scalar (128 + 32 bytes).
            function addC(m, pC, s) -> next {
                g1FromCalldata(m, pC)
                mstore(add(m, 128), s)
                next := add(m, 160)
            }

            function addK(m, a, b, c, d, s) -> next {
                store4(m, a, b, c, d)
                mstore(add(m, 128), s)
                next := add(m, 160)
            }

            function setC(m, pC) -> next {
                next := addC(m, pC, 1)
            }

            function setK(m, a, b, c, d) -> next {
                next := addK(m, a, b, c, d, 1)
            }

            // G1MSM checks every point: canonical, on the curve and in G1. All the gas, as on BN254:
            // a repricing must not make it refuse honest proofs. An invalid point (W', which the
            // transcript does not absorb, reaches it) burns that gas: callers that must not lose
            // theirs bound it.
            function sumP(pP, m) {
                let success := staticcall(sub(gas(), 2000), 0x0c, pP, sub(m, pP), pP, 128)
                if iszero(and(success, eq(returndatasize(), 128))) {
                    precompileFailed()
                }
            }

            // STEP 7: shplonk.js, computeQuotients, computeF, computeE and computeJ, and the left
            // point of isValidPairing: q_0 = Z_{T_0}(y), q_i = alpha^i·Z_{T_0}(y)/Z_{T_i}(y) and
            // P = F - E - J + y·[W'] = [f_0] + sum_i q_i·[f_i] - (r_0(y) + sum_i q_i·r_i(y))·[1]_1
            // - q_0·[W] + y·[W'], the negations in the scalars: the contract never negates a point.
            // The fixed [f_i] are the vkey's. P is written at pP, the free memory.
            function computeP() -> pP {
                pP := mload(0x40)
                let alpha := mload(pAlpha)
                let alphaPow := 1
                let quotient
                let zt0 := mload(pZt0)
                let e := mload(pR0)
                // f0
                let m := setK(pP, f0_0, f0_1, f0_2, f0_3)
                // f1
                alphaPow := mulmod(alphaPow, alpha, mload(0x60))
                quotient := mulmod(alphaPow, mulmod(zt0, mload(pInvZt1), mload(0x60)), mload(0x60))
                e := addmod(e, mulmod(quotient, mload(pR1), mload(0x60)), mload(0x60))
                m := addK(m, f1_0, f1_1, f1_2, f1_3, quotient)
                // f2
                alphaPow := mulmod(alphaPow, alpha, mload(0x60))
                quotient := mulmod(alphaPow, mulmod(zt0, mload(pInvZt2), mload(0x60)), mload(0x60))
                e := addmod(e, mulmod(quotient, mload(pR2), mload(0x60)), mload(0x60))
                m := addK(m, f2_0, f2_1, f2_2, f2_3, quotient)
                // f3
                alphaPow := mulmod(alphaPow, alpha, mload(0x60))
                quotient := mulmod(alphaPow, mulmod(zt0, mload(pInvZt3), mload(0x60)), mload(0x60))
                e := addmod(e, mulmod(quotient, mload(pR3), mload(0x60)), mload(0x60))
                m := addC(m, pF3, quotient)
                // f4
                alphaPow := mulmod(alphaPow, alpha, mload(0x60))
                quotient := mulmod(alphaPow, mulmod(zt0, mload(pInvZt4), mload(0x60)), mload(0x60))
                e := addmod(e, mulmod(quotient, mload(pR4), mload(0x60)), mload(0x60))
                m := addC(m, pF4, quotient)
                // f5
                alphaPow := mulmod(alphaPow, alpha, mload(0x60))
                quotient := mulmod(alphaPow, mulmod(zt0, mload(pInvZt5), mload(0x60)), mload(0x60))
                e := addmod(e, mulmod(quotient, mload(pR5), mload(0x60)), mload(0x60))
                m := addC(m, pF5, quotient)
                // f6
                alphaPow := mulmod(alphaPow, alpha, mload(0x60))
                quotient := mulmod(alphaPow, mulmod(zt0, mload(pInvZt6), mload(0x60)), mload(0x60))
                e := addmod(e, mulmod(quotient, mload(pR6), mload(0x60)), mload(0x60))
                m := addC(m, pF6, quotient)
                // f7
                alphaPow := mulmod(alphaPow, alpha, mload(0x60))
                quotient := mulmod(alphaPow, mulmod(zt0, mload(pInvZt7), mload(0x60)), mload(0x60))
                e := addmod(e, mulmod(quotient, mload(pR7), mload(0x60)), mload(0x60))
                m := addC(m, pF7, quotient)
                // f8
                alphaPow := mulmod(alphaPow, alpha, mload(0x60))
                quotient := mulmod(alphaPow, mulmod(zt0, mload(pInvZt8), mload(0x60)), mload(0x60))
                e := addmod(e, mulmod(quotient, mload(pR8), mload(0x60)), mload(0x60))
                m := addC(m, pF8, quotient)
                // f9
                alphaPow := mulmod(alphaPow, alpha, mload(0x60))
                quotient := mulmod(alphaPow, mulmod(zt0, mload(pInvZt9), mload(0x60)), mload(0x60))
                e := addmod(e, mulmod(quotient, mload(pR9), mload(0x60)), mload(0x60))
                m := addC(m, pF9, quotient)
                // f10
                alphaPow := mulmod(alphaPow, alpha, mload(0x60))
                quotient := mulmod(alphaPow, mulmod(zt0, mload(pInvZt10), mload(0x60)), mload(0x60))
                e := addmod(e, mulmod(quotient, mload(pR10), mload(0x60)), mload(0x60))
                m := addC(m, pF10, quotient)
                // -E = -e·[1]_1
                m := addK(m, G1_0, G1_1, G1_2, G1_3, sub(mload(0x60), e))
                // -J = -q_0·[W]
                m := addC(m, pW, sub(mload(0x60), zt0))
                // y·[W']
                m := addC(m, pWp, mload(pY))
                sumP(pP, m)
            }

            // STEP 7: shplonk.js, isValidPairing: e(P, [1]_2)·e([W'], -[x]_2) = 1, from P at pP, two
            // pairs of a G1 and a G2 point.
            function checkPairing(pP) -> isOk {
                // EIP-2537's 0x0f, two pairs of 128 + 256 bytes.
                let m := add(pP, 128)
                store4(m, G2_0, G2_1, G2_2, G2_3)
                store4(add(m, 128), G2_4, G2_5, G2_6, G2_7)
                g1FromCalldata(add(m, 256), pWp)
                store4(add(m, 384), NX2_0, NX2_1, NX2_2, NX2_3)
                store4(add(m, 512), NX2_4, NX2_5, NX2_6, NX2_7)
                let success := staticcall(sub(gas(), 2000), 0x0f, pP, 768, pP, 0x20)
                if iszero(and(success, eq(returndatasize(), 0x20))) {
                    precompileFailed()
                }
                // The precompile's answer, 32 bytes, is 1 (snarkjs takes any non-zero word).
                isOk := eq(mload(pP), 1)
            }

            mstore(0x40, lastMem)

            // STEPS 1-3: the proof and the publics are well-formed
            checkInput()

            // STEP 4: the challenges
            computeChallenges()

            // STEP 5: Z_H(xi), the Zi and Q(xi)
            computeZh()
            computeZi()
            computeQ()

            // STEP 6: the z_s, and inv
            computeZ()
            computeInversions()

            // STEP 7: the SHPLONK opening, with a pairing
            computeR()
            let pP := computeP()
            let isValid := checkPairing(pP)

            mstore(0, isValid)
            return(0, 0x20)
        }
    }
}
