// GENERATED FILE -- DO NOT EDIT BY HAND
//
// Regenerate with: ddl build examples/cam_lookup.ddl -o examples/cam_lookup.v
//
// Verilog-2005. No `$clog2`, no width casts in expressions and no
// function calls: all three make GowinSynthesis exit with an empty log.

module CamServer__u16__u32__8 (
    input         clk,
    input         rst_n,
    input  [1:0]  req_wsalt,
    output [1:0]  req_rsalt,
    input  [99:0] req_data,
    output [1:0]  rsp_wsalt,
    input  [1:0]  rsp_rsalt,
    output [67:0] rsp_data
);

  reg [7:0] v_table__valid;
  reg [127:0] v_table__keys;
  reg [255:0] v_table__vals;
  reg [3:0] v_state;
  reg [1:0] v_req_rsalt_q;
  reg [33:0] v_rsp_e0;
  reg [33:0] v_rsp_e1;
  reg [1:0] v_rsp_wsalt_q;
  reg [15:0] v__local0_k_r;
  reg [47:0] v_e_r;
  reg [15:0] v_k_r;
  reg [31:0] v_v_r;
  reg [7:0] v___s1_hits;
  reg [7:0] v___s2_hits;
  reg [7:0] v___s3_hits;

  wire v_req_empty = req_wsalt == v_req_rsalt_q;
  wire v_req_ridx = v_req_rsalt_q[0] ^ v_req_rsalt_q[1];
  wire [49:0] v_req_item = v_req_ridx ? req_data[99:50] : req_data[49:0];
  wire v_rsp_full = v_rsp_wsalt_q == (~rsp_rsalt);
  wire w_21 = !v_rsp_full;
  wire v_rsp_widx = v_rsp_wsalt_q[0] ^ v_rsp_wsalt_q[1];
  wire v_in_s0 = v_state == 4'd0;
  wire v_in_s1 = v_state == 4'd1;
  wire v_in_s2 = v_state == 4'd2;
  wire v_in_s3 = v_state == 4'd3;
  wire v_in_s4 = v_state == 4'd4;
  wire v_in_s5 = v_state == 4'd5;
  wire v_in_s6 = v_state == 4'd6;
  wire v_in_s7 = v_state == 4'd7;
  wire v_in_s8 = v_state == 4'd8;
  wire v_in_s9 = v_state == 4'd9;
  wire v_in_s10 = v_state == 4'hA;
  wire v_fire_s0 = v_in_s0 & (!v_req_empty);
  wire v_fire_s2 = v_in_s2 & w_21;
  wire v_fire_s3 = v_in_s3 & w_21;
  wire v_fire_s5 = v_in_s5 & w_21;
  wire v_fire_s6 = v_in_s6 & w_21;
  wire v_fire_s8 = v_in_s8 & w_21;
  wire v_fire_s9 = v_in_s9 & w_21;
  wire v_fire_s10 = v_in_s10 & w_21;
  wire [1:0] v_sel_s0 = v_req_item[49:48];
  wire [15:0] v_k = v_req_item[47:32];
  wire [47:0] v_e = v_req_item[47:0];
  wire [15:0] v__local0_k = v_req_item[47:32];
  wire [7:0] w_66 = 8'd0;
  wire [7:0] w_68 = v_table__valid >> 1'b0;
  wire [7:0] w_74 = {w_66[7:1], ((w_68[0]) & (v_table__keys[15:0] == v_k_r))};
  wire [7:0] w_76 = v_table__valid >> 1'b1;
  wire [7:0] w_83 = {w_74[7:2], ((w_76[0]) & (v_table__keys[31:16] == v_k_r)), w_74[0]};
  wire [7:0] w_85 = v_table__valid >> 2'd2;
  wire [7:0] w_92 = {w_83[7:3], ((w_85[0]) & (v_table__keys[47:32] == v_k_r)), w_83[1:0]};
  wire [7:0] w_94 = v_table__valid >> 2'd3;
  wire [7:0] w_101 = {w_92[7:4], ((w_94[0]) & (v_table__keys[63:48] == v_k_r)), w_92[2:0]};
  wire [7:0] w_103 = v_table__valid >> 3'd4;
  wire [7:0] w_110 = {w_101[7:5], ((w_103[0]) & (v_table__keys[79:64] == v_k_r)), w_101[3:0]};
  wire [7:0] w_112 = v_table__valid >> 3'd5;
  wire [7:0] w_119 = {w_110[7:6], ((w_112[0]) & (v_table__keys[95:80] == v_k_r)), w_110[4:0]};
  wire [7:0] w_121 = v_table__valid >> 3'd6;
  wire [7:0] w_128 = {w_119[7], ((w_121[0]) & (v_table__keys[111:96] == v_k_r)), w_119[5:0]};
  wire [7:0] w_130 = v_table__valid >> 3'd7;
  wire [7:0] w_136 = {((w_130[0]) & (v_table__keys[127:112] == v_k_r)), w_128[6:0]};
  wire v___s1_found = w_136 != 8'd0;
  wire [31:0] v___s1_out_val = (((w_136[0] ? v_table__vals[31:0] : 32'd0) | (w_136[1] ? v_table__vals[63:32] : 32'd0)) | ((w_136[2] ? v_table__vals[95:64] : 32'd0) | (w_136[3] ? v_table__vals[127:96] : 32'd0))) | (((w_136[4] ? v_table__vals[159:128] : 32'd0) | (w_136[5] ? v_table__vals[191:160] : 32'd0)) | ((w_136[6] ? v_table__vals[223:192] : 32'd0) | (w_136[7] ? v_table__vals[255:224] : 32'd0)));
  wire [32:0] v___st_expr_0 = v___s1_found ? {1'b1, v___s1_out_val} : 33'd0;
  wire v_sel_s1 = v___st_expr_0[32];
  wire [31:0] v_v = v___st_expr_0[31:0];
  wire [15:0] v___s2_key = v_e_r[47:32];
  wire [31:0] v___s2_val = v_e_r[31:0];
  wire [7:0] w_195 = 8'd0;
  wire [7:0] w_197 = v_table__valid >> 1'b0;
  wire [7:0] w_203 = {w_195[7:1], ((w_197[0]) & (v_table__keys[15:0] == v___s2_key))};
  wire [7:0] w_205 = v_table__valid >> 1'b1;
  wire [7:0] w_212 = {w_203[7:2], ((w_205[0]) & (v_table__keys[31:16] == v___s2_key)), w_203[0]};
  wire [7:0] w_214 = v_table__valid >> 2'd2;
  wire [7:0] w_221 = {w_212[7:3], ((w_214[0]) & (v_table__keys[47:32] == v___s2_key)), w_212[1:0]};
  wire [7:0] w_223 = v_table__valid >> 2'd3;
  wire [7:0] w_230 = {w_221[7:4], ((w_223[0]) & (v_table__keys[63:48] == v___s2_key)), w_221[2:0]};
  wire [7:0] w_232 = v_table__valid >> 3'd4;
  wire [7:0] w_239 = {w_230[7:5], ((w_232[0]) & (v_table__keys[79:64] == v___s2_key)), w_230[3:0]};
  wire [7:0] w_241 = v_table__valid >> 3'd5;
  wire [7:0] w_248 = {w_239[7:6], ((w_241[0]) & (v_table__keys[95:80] == v___s2_key)), w_239[4:0]};
  wire [7:0] w_250 = v_table__valid >> 3'd6;
  wire [7:0] w_257 = {w_248[7], ((w_250[0]) & (v_table__keys[111:96] == v___s2_key)), w_248[5:0]};
  wire [7:0] w_259 = v_table__valid >> 3'd7;
  wire [7:0] w_265 = {((w_259[0]) & (v_table__keys[127:112] == v___s2_key)), w_257[6:0]};
  wire w_266 = w_265[0];
  wire w_267 = w_265[1];
  wire w_268 = w_265[2];
  wire w_269 = w_265[3];
  wire w_270 = w_265[4];
  wire w_271 = w_265[5];
  wire w_272 = w_265[6];
  wire w_273 = w_265[7];
  wire w_274 = w_266 | w_267;
  wire w_277 = w_268 | w_269;
  wire w_280 = w_274 | w_277;
  wire w_285 = w_270 | w_271;
  wire w_288 = w_272 | w_273;
  wire w_291 = w_285 | w_288;
  wire v___s2_found = w_280 | w_291;
  wire [2:0] v___s2_h_idx = {((!w_280) & w_291), (w_280 ? {((!w_274) & w_277), (w_274 ? ((!w_266) & w_267) : ((!w_268) & w_269))} : {((!w_285) & w_288), (w_285 ? ((!w_270) & w_271) : ((!w_272) & w_273))})};
  wire [7:0] w_301 = ~v_table__valid;
  wire w_302 = w_301[0];
  wire w_303 = w_301[1];
  wire w_304 = w_301[2];
  wire w_305 = w_301[3];
  wire w_306 = w_301[4];
  wire w_307 = w_301[5];
  wire w_308 = w_301[6];
  wire w_309 = w_301[7];
  wire w_310 = w_302 | w_303;
  wire w_313 = w_304 | w_305;
  wire w_316 = w_310 | w_313;
  wire w_321 = w_306 | w_307;
  wire w_324 = w_308 | w_309;
  wire w_327 = w_321 | w_324;
  wire v___s2_has_free = w_316 | w_327;
  wire [2:0] v___s2_free_idx = {((!w_316) & w_327), (w_316 ? {((!w_310) & w_313), (w_310 ? ((!w_302) & w_303) : ((!w_304) & w_305))} : {((!w_321) & w_324), (w_321 ? ((!w_306) & w_307) : ((!w_308) & w_309))})};
  wire v___s2_do_insert = (!v___s2_found) & v___s2_has_free;
  wire v_branch_s4 = v___s2_found | v___s2_has_free;
  wire [2:0] v___s2_wr_idx = v___s2_found ? v___s2_h_idx : v___s2_free_idx;
  wire [7:0] w_423 = 8'd0;
  wire [7:0] w_425 = v_table__valid >> 1'b0;
  wire [7:0] w_431 = {w_423[7:1], ((w_425[0]) & (v_table__keys[15:0] == v__local0_k_r))};
  wire [7:0] w_433 = v_table__valid >> 1'b1;
  wire [7:0] w_440 = {w_431[7:2], ((w_433[0]) & (v_table__keys[31:16] == v__local0_k_r)), w_431[0]};
  wire [7:0] w_442 = v_table__valid >> 2'd2;
  wire [7:0] w_449 = {w_440[7:3], ((w_442[0]) & (v_table__keys[47:32] == v__local0_k_r)), w_440[1:0]};
  wire [7:0] w_451 = v_table__valid >> 2'd3;
  wire [7:0] w_458 = {w_449[7:4], ((w_451[0]) & (v_table__keys[63:48] == v__local0_k_r)), w_449[2:0]};
  wire [7:0] w_460 = v_table__valid >> 3'd4;
  wire [7:0] w_467 = {w_458[7:5], ((w_460[0]) & (v_table__keys[79:64] == v__local0_k_r)), w_458[3:0]};
  wire [7:0] w_469 = v_table__valid >> 3'd5;
  wire [7:0] w_476 = {w_467[7:6], ((w_469[0]) & (v_table__keys[95:80] == v__local0_k_r)), w_467[4:0]};
  wire [7:0] w_478 = v_table__valid >> 3'd6;
  wire [7:0] w_485 = {w_476[7], ((w_478[0]) & (v_table__keys[111:96] == v__local0_k_r)), w_476[5:0]};
  wire [7:0] w_487 = v_table__valid >> 3'd7;
  wire [7:0] w_493 = {((w_487[0]) & (v_table__keys[127:112] == v__local0_k_r)), w_485[6:0]};
  wire v_branch_s7 = w_493 != 8'd0;
  wire v_rsp_take = (((((v_fire_s2 | v_fire_s3) | v_fire_s5) | v_fire_s6) | v_fire_s8) | v_fire_s9) | v_fire_s10;
  wire [33:0] w_533 = v_in_s10 ? 34'h200000000 : (v_in_s9 ? 34'h100000000 : (v_in_s8 ? 34'h200000000 : (v_in_s6 ? 34'h300000000 : (v_in_s5 ? 34'h200000000 : (v_in_s3 ? 34'h100000000 : {2'd0, v_v_r})))));
  reg [3:0] w_567;
  reg [3:0] w_573;

  always @* begin
    case (v_sel_s1)
      1'b1: w_567 = 4'd2;
      default: w_567 = 4'd3;
    endcase
  end

  always @* begin
    case (v_sel_s0)
      2'd0: w_573 = 4'd1;
      2'd1: w_573 = 4'd4;
      2'd2: w_573 = 4'd7;
      default: w_573 = 4'hA;
    endcase
  end

  assign req_rsalt = v_req_rsalt_q;
  assign rsp_wsalt = v_rsp_wsalt_q;
  assign rsp_data = {v_rsp_e1, v_rsp_e0};

  always @(posedge clk) begin
    if (!rst_n) begin
      v_table__valid <= 8'd0;
      v_table__keys <= 128'd0;
      v_table__vals <= 256'd0;
      v_state <= 4'd0;
      v_req_rsalt_q <= 2'd0;
      v_rsp_e0 <= 34'd0;
      v_rsp_e1 <= 34'd0;
      v_rsp_wsalt_q <= 2'd0;
      v__local0_k_r <= 16'd0;
      v_e_r <= 48'd0;
      v_k_r <= 16'd0;
      v_v_r <= 32'd0;
      v___s1_hits <= 8'd0;
      v___s2_hits <= 8'd0;
      v___s3_hits <= 8'd0;
    end else begin
      v_table__valid <= (v_fire_s10 ? 8'd0 : (v_in_s7 ? (v_table__valid & (~w_493)) : (v_in_s4 ? (v___s2_do_insert ? (v_table__valid | (({{7{1'b0}}, 1'b1}) << v___s2_free_idx)) : v_table__valid) : v_table__valid)));
      v_table__keys <= (v_in_s4 ? (v___s2_do_insert ? {((v___s2_free_idx == 3'd7) ? v___s2_key : v_table__keys[127:112]), ((v___s2_free_idx == 3'd6) ? v___s2_key : v_table__keys[111:96]), ((v___s2_free_idx == 3'd5) ? v___s2_key : v_table__keys[95:80]), ((v___s2_free_idx == 3'd4) ? v___s2_key : v_table__keys[79:64]), ((v___s2_free_idx == 3'd3) ? v___s2_key : v_table__keys[63:48]), ((v___s2_free_idx == 3'd2) ? v___s2_key : v_table__keys[47:32]), ((v___s2_free_idx == 3'd1) ? v___s2_key : v_table__keys[31:16]), ((v___s2_free_idx == 3'd0) ? v___s2_key : v_table__keys[15:0])} : v_table__keys) : v_table__keys);
      v_table__vals <= (v_in_s4 ? (v_branch_s4 ? {((v___s2_wr_idx == 3'd7) ? v___s2_val : v_table__vals[255:224]), ((v___s2_wr_idx == 3'd6) ? v___s2_val : v_table__vals[223:192]), ((v___s2_wr_idx == 3'd5) ? v___s2_val : v_table__vals[191:160]), ((v___s2_wr_idx == 3'd4) ? v___s2_val : v_table__vals[159:128]), ((v___s2_wr_idx == 3'd3) ? v___s2_val : v_table__vals[127:96]), ((v___s2_wr_idx == 3'd2) ? v___s2_val : v_table__vals[95:64]), ((v___s2_wr_idx == 3'd1) ? v___s2_val : v_table__vals[63:32]), ((v___s2_wr_idx == 3'd0) ? v___s2_val : v_table__vals[31:0])} : v_table__vals) : v_table__vals);
      v_state <= (((((((((((v_fire_s0 | v_in_s1) | v_fire_s2) | v_fire_s3) | v_in_s4) | v_fire_s5) | v_fire_s6) | v_in_s7) | v_fire_s8) | v_fire_s9) | v_fire_s10) ? (v_fire_s0 ? w_573 : (v_in_s1 ? w_567 : (v_fire_s2 ? 4'd0 : (v_fire_s3 ? 4'd0 : (v_in_s4 ? (v_branch_s4 ? 4'd5 : 4'd6) : (v_fire_s5 ? 4'd0 : (v_fire_s6 ? 4'd0 : (v_in_s7 ? (v_branch_s7 ? 4'd8 : 4'd9) : (v_fire_s8 ? 4'd0 : (v_fire_s9 ? 4'd0 : (v_fire_s10 ? 4'd0 : 4'd0))))))))))) : v_state);
      v_req_rsalt_q <= (v_fire_s0 ? (v_req_rsalt_q ^ (v_req_ridx ? 2'd2 : 2'd1)) : v_req_rsalt_q);
      v_rsp_e0 <= ((v_rsp_take & (!v_rsp_widx)) ? w_533 : v_rsp_e0);
      v_rsp_e1 <= ((v_rsp_take & v_rsp_widx) ? w_533 : v_rsp_e1);
      v_rsp_wsalt_q <= (v_rsp_take ? (v_rsp_wsalt_q ^ (v_rsp_widx ? 2'd2 : 2'd1)) : v_rsp_wsalt_q);
      v__local0_k_r <= (v_fire_s0 ? v__local0_k : v__local0_k_r);
      v_e_r <= (v_fire_s0 ? v_e : v_e_r);
      v_k_r <= (v_fire_s0 ? v_k : v_k_r);
      v_v_r <= (v_in_s1 ? v_v : v_v_r);
      v___s1_hits <= (v_in_s1 ? w_136 : v___s1_hits);
      v___s2_hits <= (v_in_s4 ? w_265 : v___s2_hits);
      v___s3_hits <= (v_in_s7 ? w_493 : v___s3_hits);
    end
  end

endmodule

module cam_lookup_core (
    input         clk,
    input         rst_n,
    input  [1:0]  req_wsalt,
    output [1:0]  req_rsalt,
    input  [99:0] req_data,
    output [1:0]  rsp_wsalt,
    input  [1:0]  rsp_rsalt,
    output [67:0] rsp_data
);

  CamServer__u16__u32__8 u_CamServer__u16__u32__8 (
    .clk       (clk),
    .rst_n     (rst_n),
    .req_wsalt (req_wsalt),
    .req_rsalt (req_rsalt),
    .req_data  (req_data),
    .rsp_wsalt (rsp_wsalt),
    .rsp_rsalt (rsp_rsalt),
    .rsp_data  (rsp_data)
  );

endmodule

module ddl_wport_to_salt_50 (
    input         clk,
    input         rst_n,
    output [1:0]  o_wsalt,
    input  [1:0]  o_rsalt,
    output [99:0] o_data,
    output        can_receive,
    input         receive_en,
    input  [49:0] data_write_in
);

  reg [49:0] v_o_e0;
  reg [49:0] v_o_e1;
  reg [1:0] v_o_wsalt_q;

  wire v_o_widx = v_o_wsalt_q[0] ^ v_o_wsalt_q[1];
  wire v_o_full = v_o_wsalt_q == (~o_rsalt);
  wire v_room = !v_o_full;
  wire v_push = receive_en & v_room;

  assign can_receive = v_room;
  assign o_data = {v_o_e1, v_o_e0};
  assign o_wsalt = v_o_wsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_o_e0 <= 50'd0;
      v_o_e1 <= 50'd0;
      v_o_wsalt_q <= 2'd0;
    end else begin
      v_o_e0 <= ((v_push & (!v_o_widx)) ? data_write_in : v_o_e0);
      v_o_e1 <= ((v_push & v_o_widx) ? data_write_in : v_o_e1);
      v_o_wsalt_q <= (v_push ? (v_o_wsalt_q ^ (v_o_widx ? 2'd2 : 2'd1)) : v_o_wsalt_q);
    end
  end

endmodule

module ddl_salt_to_rport_34 (
    input         clk,
    input         rst_n,
    input  [1:0]  i_wsalt,
    output [1:0]  i_rsalt,
    input  [67:0] i_data,
    output        has_data,
    input         drop_item,
    output [33:0] data_read_out
);

  reg [1:0] v_rsalt_q;

  wire v_i_empty = i_wsalt == v_rsalt_q;
  wire v_has_item = !v_i_empty;
  wire v_i_ridx = v_rsalt_q[0] ^ v_rsalt_q[1];
  wire [33:0] v_i_item = v_i_ridx ? i_data[67:34] : i_data[33:0];
  wire v_take = v_has_item & drop_item;

  assign data_read_out = v_i_item;
  assign has_data = v_has_item;
  assign i_rsalt = v_rsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_rsalt_q <= 2'd0;
    end else begin
      v_rsalt_q <= (v_take ? (v_rsalt_q ^ (v_i_ridx ? 2'd2 : 2'd1)) : v_rsalt_q);
    end
  end

endmodule

module cam_lookup (
    input         clk,
    input         rst_n,
    output        req_can_receive,
    input         req_receive_en,
    input  [49:0] req_data_write_in,
    output        rsp_has_data,
    input         rsp_drop_item,
    output [33:0] rsp_data_read_out
);

  wire [1:0] req_wsalt;
  wire [1:0] req_rsalt;
  wire [99:0] req_data;
  wire [1:0] rsp_wsalt;
  wire [1:0] rsp_rsalt;
  wire [67:0] rsp_data;

  ddl_wport_to_salt_50 u_req_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .o_wsalt       (req_wsalt),
    .o_rsalt       (req_rsalt),
    .o_data        (req_data),
    .can_receive   (req_can_receive),
    .receive_en    (req_receive_en),
    .data_write_in (req_data_write_in)
  );

  ddl_salt_to_rport_34 u_rsp_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .i_wsalt       (rsp_wsalt),
    .i_rsalt       (rsp_rsalt),
    .i_data        (rsp_data),
    .has_data      (rsp_has_data),
    .drop_item     (rsp_drop_item),
    .data_read_out (rsp_data_read_out)
  );

  cam_lookup_core u_cam_lookup_core (
    .clk       (clk),
    .rst_n     (rst_n),
    .req_wsalt (req_wsalt),
    .req_rsalt (req_rsalt),
    .req_data  (req_data),
    .rsp_wsalt (rsp_wsalt),
    .rsp_rsalt (rsp_rsalt),
    .rsp_data  (rsp_data)
  );

endmodule
