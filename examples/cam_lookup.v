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
  reg v___s1_done;
  reg [7:0] v___s1_hits;
  reg [32:0] v___s1_ret;
  reg v___s2_done;
  reg [7:0] v___s2_hits;
  reg v___s2_ret;
  reg v___s3_done;
  reg [7:0] v___s3_hits;
  reg v___s3_ret;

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
  wire [7:0] w_68 = 8'd0;
  wire [7:0] w_70 = v_table__valid >> 1'b0;
  wire [7:0] w_76 = {w_68[7:1], ((w_70[0]) & (v_table__keys[15:0] == v_k_r))};
  wire [7:0] w_78 = v_table__valid >> 1'b1;
  wire [7:0] w_85 = {w_76[7:2], ((w_78[0]) & (v_table__keys[31:16] == v_k_r)), w_76[0]};
  wire [7:0] w_87 = v_table__valid >> 2'd2;
  wire [7:0] w_94 = {w_85[7:3], ((w_87[0]) & (v_table__keys[47:32] == v_k_r)), w_85[1:0]};
  wire [7:0] w_96 = v_table__valid >> 2'd3;
  wire [7:0] w_103 = {w_94[7:4], ((w_96[0]) & (v_table__keys[63:48] == v_k_r)), w_94[2:0]};
  wire [7:0] w_105 = v_table__valid >> 3'd4;
  wire [7:0] w_112 = {w_103[7:5], ((w_105[0]) & (v_table__keys[79:64] == v_k_r)), w_103[3:0]};
  wire [7:0] w_114 = v_table__valid >> 3'd5;
  wire [7:0] w_121 = {w_112[7:6], ((w_114[0]) & (v_table__keys[95:80] == v_k_r)), w_112[4:0]};
  wire [7:0] w_123 = v_table__valid >> 3'd6;
  wire [7:0] w_130 = {w_121[7], ((w_123[0]) & (v_table__keys[111:96] == v_k_r)), w_121[5:0]};
  wire [7:0] w_132 = v_table__valid >> 3'd7;
  wire [7:0] w_138 = {((w_132[0]) & (v_table__keys[127:112] == v_k_r)), w_130[6:0]};
  wire v___s1_found = ((w_138[0] | w_138[1]) | (w_138[2] | w_138[3])) | ((w_138[4] | w_138[5]) | (w_138[6] | w_138[7]));
  wire w_212 = !v___s1_found;
  wire [32:0] v___st_expr_0 = w_212 ? 33'd0 : (v___s1_found ? {1'b1, ((((w_138[0] ? v_table__vals[31:0] : 32'd0) | (w_138[1] ? v_table__vals[63:32] : 32'd0)) | ((w_138[2] ? v_table__vals[95:64] : 32'd0) | (w_138[3] ? v_table__vals[127:96] : 32'd0))) | (((w_138[4] ? v_table__vals[159:128] : 32'd0) | (w_138[5] ? v_table__vals[191:160] : 32'd0)) | ((w_138[6] ? v_table__vals[223:192] : 32'd0) | (w_138[7] ? v_table__vals[255:224] : 32'd0))))} : 33'd0);
  wire v_sel_s1 = v___st_expr_0[32];
  wire [31:0] v_v = v___st_expr_0[31:0];
  wire [15:0] v___s2_key = v_e_r[47:32];
  wire [31:0] v___s2_val = v_e_r[31:0];
  wire [7:0] w_238 = 8'd0;
  wire [7:0] w_240 = v_table__valid >> 1'b0;
  wire [7:0] w_246 = {w_238[7:1], ((w_240[0]) & (v_table__keys[15:0] == v___s2_key))};
  wire [7:0] w_248 = v_table__valid >> 1'b1;
  wire [7:0] w_255 = {w_246[7:2], ((w_248[0]) & (v_table__keys[31:16] == v___s2_key)), w_246[0]};
  wire [7:0] w_257 = v_table__valid >> 2'd2;
  wire [7:0] w_264 = {w_255[7:3], ((w_257[0]) & (v_table__keys[47:32] == v___s2_key)), w_255[1:0]};
  wire [7:0] w_266 = v_table__valid >> 2'd3;
  wire [7:0] w_273 = {w_264[7:4], ((w_266[0]) & (v_table__keys[63:48] == v___s2_key)), w_264[2:0]};
  wire [7:0] w_275 = v_table__valid >> 3'd4;
  wire [7:0] w_282 = {w_273[7:5], ((w_275[0]) & (v_table__keys[79:64] == v___s2_key)), w_273[3:0]};
  wire [7:0] w_284 = v_table__valid >> 3'd5;
  wire [7:0] w_291 = {w_282[7:6], ((w_284[0]) & (v_table__keys[95:80] == v___s2_key)), w_282[4:0]};
  wire [7:0] w_293 = v_table__valid >> 3'd6;
  wire [7:0] w_300 = {w_291[7], ((w_293[0]) & (v_table__keys[111:96] == v___s2_key)), w_291[5:0]};
  wire [7:0] w_302 = v_table__valid >> 3'd7;
  wire [7:0] w_308 = {((w_302[0]) & (v_table__keys[127:112] == v___s2_key)), w_300[6:0]};
  wire w_309 = w_308[0];
  wire w_310 = w_308[1];
  wire w_311 = w_308[2];
  wire w_312 = w_308[3];
  wire w_313 = w_308[4];
  wire w_314 = w_308[5];
  wire w_315 = w_308[6];
  wire w_316 = w_308[7];
  wire w_317 = w_309 | w_310;
  wire w_320 = w_311 | w_312;
  wire w_323 = w_317 | w_320;
  wire w_328 = w_313 | w_314;
  wire w_331 = w_315 | w_316;
  wire w_334 = w_328 | w_331;
  wire v___s2_found = w_323 | w_334;
  wire [2:0] v___s2_h_idx = {((!w_323) & w_334), (w_323 ? {((!w_317) & w_320), (w_317 ? ((!w_309) & w_310) : ((!w_311) & w_312))} : {((!w_328) & w_331), (w_328 ? ((!w_313) & w_314) : ((!w_315) & w_316))})};
  wire [255:0] w_379 = v___s2_found ? {((v___s2_h_idx == 3'd7) ? v___s2_val : v_table__vals[255:224]), ((v___s2_h_idx == 3'd6) ? v___s2_val : v_table__vals[223:192]), ((v___s2_h_idx == 3'd5) ? v___s2_val : v_table__vals[191:160]), ((v___s2_h_idx == 3'd4) ? v___s2_val : v_table__vals[159:128]), ((v___s2_h_idx == 3'd3) ? v___s2_val : v_table__vals[127:96]), ((v___s2_h_idx == 3'd2) ? v___s2_val : v_table__vals[95:64]), ((v___s2_h_idx == 3'd1) ? v___s2_val : v_table__vals[63:32]), ((v___s2_h_idx == 3'd0) ? v___s2_val : v_table__vals[31:0])} : v_table__vals;
  wire w_380 = !v___s2_found;
  wire [7:0] w_381 = ~v_table__valid;
  wire w_382 = w_381[0];
  wire w_383 = w_381[1];
  wire w_384 = w_381[2];
  wire w_385 = w_381[3];
  wire w_386 = w_381[4];
  wire w_387 = w_381[5];
  wire w_388 = w_381[6];
  wire w_389 = w_381[7];
  wire w_390 = w_382 | w_383;
  wire w_393 = w_384 | w_385;
  wire w_396 = w_390 | w_393;
  wire w_401 = w_386 | w_387;
  wire w_404 = w_388 | w_389;
  wire w_407 = w_401 | w_404;
  wire v___s2_has_free = w_396 | w_407;
  wire [2:0] v___s2_free_idx = {((!w_396) & w_407), (w_396 ? {((!w_390) & w_393), (w_390 ? ((!w_382) & w_383) : ((!w_384) & w_385))} : {((!w_401) & w_404), (w_401 ? ((!w_386) & w_387) : ((!w_388) & w_389))})};
  wire w_417 = !v___s2_has_free;
  wire w_420 = w_417 ? 1'b1 : v___s2_found;
  wire w_422 = !w_420;
  wire v_branch_s4 = w_380 ? (w_422 ? 1'b1 : (w_417 ? 1'b0 : v___s2_found)) : v___s2_found;
  wire [7:0] w_518 = 8'd0;
  wire [7:0] w_520 = v_table__valid >> 1'b0;
  wire [7:0] w_526 = {w_518[7:1], ((w_520[0]) & (v_table__keys[15:0] == v__local0_k_r))};
  wire [7:0] w_528 = v_table__valid >> 1'b1;
  wire [7:0] w_535 = {w_526[7:2], ((w_528[0]) & (v_table__keys[31:16] == v__local0_k_r)), w_526[0]};
  wire [7:0] w_537 = v_table__valid >> 2'd2;
  wire [7:0] w_544 = {w_535[7:3], ((w_537[0]) & (v_table__keys[47:32] == v__local0_k_r)), w_535[1:0]};
  wire [7:0] w_546 = v_table__valid >> 2'd3;
  wire [7:0] w_553 = {w_544[7:4], ((w_546[0]) & (v_table__keys[63:48] == v__local0_k_r)), w_544[2:0]};
  wire [7:0] w_555 = v_table__valid >> 3'd4;
  wire [7:0] w_562 = {w_553[7:5], ((w_555[0]) & (v_table__keys[79:64] == v__local0_k_r)), w_553[3:0]};
  wire [7:0] w_564 = v_table__valid >> 3'd5;
  wire [7:0] w_571 = {w_562[7:6], ((w_564[0]) & (v_table__keys[95:80] == v__local0_k_r)), w_562[4:0]};
  wire [7:0] w_573 = v_table__valid >> 3'd6;
  wire [7:0] w_580 = {w_571[7], ((w_573[0]) & (v_table__keys[111:96] == v__local0_k_r)), w_571[5:0]};
  wire [7:0] w_582 = v_table__valid >> 3'd7;
  wire [7:0] w_588 = {((w_582[0]) & (v_table__keys[127:112] == v__local0_k_r)), w_580[6:0]};
  wire w_589 = w_588[0];
  wire w_590 = w_588[1];
  wire w_591 = w_588[2];
  wire w_592 = w_588[3];
  wire w_593 = w_588[4];
  wire w_594 = w_588[5];
  wire w_595 = w_588[6];
  wire w_596 = w_588[7];
  wire w_597 = w_589 | w_590;
  wire w_600 = w_591 | w_592;
  wire w_603 = w_597 | w_600;
  wire w_608 = w_593 | w_594;
  wire w_611 = w_595 | w_596;
  wire w_614 = w_608 | w_611;
  wire v___s3_found = w_603 | w_614;
  wire [2:0] v___s3_h_idx = {((!w_603) & w_614), (w_603 ? {((!w_597) & w_600), (w_597 ? ((!w_589) & w_590) : ((!w_591) & w_592))} : {((!w_608) & w_611), (w_608 ? ((!w_593) & w_594) : ((!w_595) & w_596))})};
  wire w_624 = !v___s3_found;
  wire w_628 = !w_624;
  wire v_branch_s7 = w_628 ? 1'b1 : (w_624 ? 1'b0 : 1'b0);
  wire v_rsp_take = (((((v_fire_s2 | v_fire_s3) | v_fire_s5) | v_fire_s6) | v_fire_s8) | v_fire_s9) | v_fire_s10;
  wire [33:0] w_675 = v_in_s10 ? 34'h200000000 : (v_in_s9 ? 34'h100000000 : (v_in_s8 ? 34'h200000000 : (v_in_s6 ? 34'h300000000 : (v_in_s5 ? 34'h200000000 : (v_in_s3 ? 34'h100000000 : {2'd0, v_v_r})))));
  reg [3:0] w_709;
  reg [3:0] w_715;

  always @* begin
    case (v_sel_s1)
      1'b1: w_709 = 4'd2;
      default: w_709 = 4'd3;
    endcase
  end

  always @* begin
    case (v_sel_s0)
      2'd0: w_715 = 4'd1;
      2'd1: w_715 = 4'd4;
      2'd2: w_715 = 4'd7;
      default: w_715 = 4'hA;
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
      v___s1_done <= 1'b0;
      v___s1_hits <= 8'd0;
      v___s1_ret <= 33'd0;
      v___s2_done <= 1'b0;
      v___s2_hits <= 8'd0;
      v___s2_ret <= 1'b0;
      v___s3_done <= 1'b0;
      v___s3_hits <= 8'd0;
      v___s3_ret <= 1'b0;
    end else begin
      v_table__valid <= (v_fire_s10 ? 8'd0 : (v_in_s7 ? (w_628 ? (v_table__valid & (~(({{7{1'b0}}, 1'b1}) << v___s3_h_idx))) : v_table__valid) : (v_in_s4 ? (w_380 ? (w_422 ? (v_table__valid | (({{7{1'b0}}, 1'b1}) << v___s2_free_idx)) : v_table__valid) : v_table__valid) : v_table__valid)));
      v_table__keys <= (v_in_s4 ? (w_380 ? (w_422 ? {((v___s2_free_idx == 3'd7) ? v___s2_key : v_table__keys[127:112]), ((v___s2_free_idx == 3'd6) ? v___s2_key : v_table__keys[111:96]), ((v___s2_free_idx == 3'd5) ? v___s2_key : v_table__keys[95:80]), ((v___s2_free_idx == 3'd4) ? v___s2_key : v_table__keys[79:64]), ((v___s2_free_idx == 3'd3) ? v___s2_key : v_table__keys[63:48]), ((v___s2_free_idx == 3'd2) ? v___s2_key : v_table__keys[47:32]), ((v___s2_free_idx == 3'd1) ? v___s2_key : v_table__keys[31:16]), ((v___s2_free_idx == 3'd0) ? v___s2_key : v_table__keys[15:0])} : v_table__keys) : v_table__keys) : v_table__keys);
      v_table__vals <= (v_in_s4 ? (w_380 ? (w_422 ? {((v___s2_free_idx == 3'd7) ? v___s2_val : w_379[255:224]), ((v___s2_free_idx == 3'd6) ? v___s2_val : w_379[223:192]), ((v___s2_free_idx == 3'd5) ? v___s2_val : w_379[191:160]), ((v___s2_free_idx == 3'd4) ? v___s2_val : w_379[159:128]), ((v___s2_free_idx == 3'd3) ? v___s2_val : w_379[127:96]), ((v___s2_free_idx == 3'd2) ? v___s2_val : w_379[95:64]), ((v___s2_free_idx == 3'd1) ? v___s2_val : w_379[63:32]), ((v___s2_free_idx == 3'd0) ? v___s2_val : w_379[31:0])} : w_379) : w_379) : v_table__vals);
      v_state <= (((((((((((v_fire_s0 | v_in_s1) | v_fire_s2) | v_fire_s3) | v_in_s4) | v_fire_s5) | v_fire_s6) | v_in_s7) | v_fire_s8) | v_fire_s9) | v_fire_s10) ? (v_fire_s0 ? w_715 : (v_in_s1 ? w_709 : (v_fire_s2 ? 4'd0 : (v_fire_s3 ? 4'd0 : (v_in_s4 ? (v_branch_s4 ? 4'd5 : 4'd6) : (v_fire_s5 ? 4'd0 : (v_fire_s6 ? 4'd0 : (v_in_s7 ? (v_branch_s7 ? 4'd8 : 4'd9) : (v_fire_s8 ? 4'd0 : (v_fire_s9 ? 4'd0 : (v_fire_s10 ? 4'd0 : 4'd0))))))))))) : v_state);
      v_req_rsalt_q <= (v_fire_s0 ? (v_req_rsalt_q ^ (v_req_ridx ? 2'd2 : 2'd1)) : v_req_rsalt_q);
      v_rsp_e0 <= ((v_rsp_take & (!v_rsp_widx)) ? w_675 : v_rsp_e0);
      v_rsp_e1 <= ((v_rsp_take & v_rsp_widx) ? w_675 : v_rsp_e1);
      v_rsp_wsalt_q <= (v_rsp_take ? (v_rsp_wsalt_q ^ (v_rsp_widx ? 2'd2 : 2'd1)) : v_rsp_wsalt_q);
      v__local0_k_r <= (v_fire_s0 ? v__local0_k : v__local0_k_r);
      v_e_r <= (v_fire_s0 ? v_e : v_e_r);
      v_k_r <= (v_fire_s0 ? v_k : v_k_r);
      v_v_r <= (v_in_s1 ? v_v : v_v_r);
      v___s1_done <= (v_in_s1 ? (w_212 ? 1'b1 : v___s1_found) : v___s1_done);
      v___s1_hits <= (v_in_s1 ? w_138 : v___s1_hits);
      v___s1_ret <= (v_in_s1 ? v___st_expr_0 : v___s1_ret);
      v___s2_done <= (v_in_s4 ? (w_380 ? (w_422 ? 1'b1 : w_420) : v___s2_found) : v___s2_done);
      v___s2_hits <= (v_in_s4 ? w_308 : v___s2_hits);
      v___s2_ret <= (v_in_s4 ? v_branch_s4 : v___s2_ret);
      v___s3_done <= (v_in_s7 ? (w_628 ? 1'b1 : w_624) : v___s3_done);
      v___s3_hits <= (v_in_s7 ? w_588 : v___s3_hits);
      v___s3_ret <= (v_in_s7 ? v_branch_s7 : v___s3_ret);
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
