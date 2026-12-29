// GENERATED FILE -- DO NOT EDIT BY HAND
//
// Regenerate with: ddl build examples/rf_lvt.ddl -o examples/rf_lvt.v
//
// Verilog-2005. No `$clog2`, no width casts in expressions and no
// function calls: all three make GowinSynthesis exit with an empty log.

module rf_lvt_core (
    input          clk,
    input          rst_n,
    input  [1:0]   req_wsalt,
    output [1:0]   req_rsalt,
    input  [191:0] req_data,
    output [1:0]   resp_wsalt,
    input  [1:0]   resp_rsalt,
    output [255:0] resp_data
);

  reg v_v0;
  reg v_v1;
  reg v_v2;
  reg [1:0] v_req_rsalt_q;
  reg [127:0] v_resp_e0;
  reg [127:0] v_resp_e1;
  reg [1:0] v_resp_wsalt_q;
  reg v_vals_fwd0_s1;
  reg [31:0] v_vals_wdata0_s1;
  reg v_vals_fwd1_s1;
  reg [31:0] v_vals_wdata1_s1;
  reg [31:0] v_sum_s2;
  reg [31:0] v_x_s2;
  reg [31:0] v_y_s2;
  reg [31:0] v_dif_s3;
  reg [31:0] v_sum_s3;
  reg [31:0] v_x_s3;
  reg [31:0] v_y_s3;

  reg [31:0] v_vals [0:255];
  reg [31:0] v_vals_q0;
  reg [31:0] v_vals_q1;

  wire v_resp_full = v_resp_wsalt_q == (~resp_rsalt);
  wire v_shift3 = !v_resp_full;
  wire v_req_ridx = v_req_rsalt_q[0] ^ v_req_rsalt_q[1];
  wire [95:0] v_req_item = v_req_ridx ? req_data[191:96] : req_data[95:0];
  wire [7:0] w_18 = v_req_item[95:88];
  wire [31:0] w_19 = v_req_item[87:56];
  wire [7:0] w_21 = v_req_item[55:48];
  wire [31:0] w_22 = v_req_item[47:16];
  wire [7:0] w_24 = v_req_item[15:8];
  wire w_26 = w_24 == w_21;
  wire [7:0] w_29 = v_req_item[7:0];
  wire w_31 = w_29 == w_21;
  wire [31:0] w_37 = v_vals_fwd0_s1 ? v_vals_wdata0_s1 : v_vals_q0;
  wire [31:0] w_41 = v_vals_fwd1_s1 ? v_vals_wdata1_s1 : v_vals_q1;
  wire [31:0] v_sum = w_37 + w_41;
  wire [31:0] v_dif = v_x_s2 - v_y_s2;
  wire [127:0] w_51 = {v_x_s3, v_y_s3, v_sum_s3, v_dif_s3};
  wire v_shift2 = (!v_v2) | v_shift3;
  wire v_shift1 = (!v_v1) | v_shift2;
  wire v_shift0 = (!v_v0) | v_shift1;
  wire v_req_empty = req_wsalt == v_req_rsalt_q;
  wire v_req_present = !v_req_empty;
  wire w_64 = v_req_present & v_shift0;
  wire v_vals_re0 = v_req_present & v_shift0;
  wire v_vals_re1 = v_req_present & v_shift0;
  wire v_push = v_shift3 & v_v2;
  wire v_resp_widx = v_resp_wsalt_q[0] ^ v_resp_wsalt_q[1];
  wire v_take = v_req_present & v_shift0;

  assign resp_data = {v_resp_e1, v_resp_e0};
  assign resp_wsalt = v_resp_wsalt_q;
  assign req_rsalt = v_req_rsalt_q;

  always @(posedge clk) begin
    if (!rst_n) begin
      v_v0 <= 1'b0;
      v_v1 <= 1'b0;
      v_v2 <= 1'b0;
      v_req_rsalt_q <= 2'd0;
      v_resp_e0 <= 128'd0;
      v_resp_e1 <= 128'd0;
      v_resp_wsalt_q <= 2'd0;
      v_vals_fwd0_s1 <= 1'b0;
      v_vals_wdata0_s1 <= 32'd0;
      v_vals_fwd1_s1 <= 1'b0;
      v_vals_wdata1_s1 <= 32'd0;
      v_sum_s2 <= 32'd0;
      v_x_s2 <= 32'd0;
      v_y_s2 <= 32'd0;
      v_dif_s3 <= 32'd0;
      v_sum_s3 <= 32'd0;
      v_x_s3 <= 32'd0;
      v_y_s3 <= 32'd0;
    end else begin
      v_v0 <= (v_shift0 ? v_req_present : v_v0);
      v_v1 <= (v_shift1 ? v_v0 : v_v1);
      v_v2 <= (v_shift2 ? v_v1 : v_v2);
      v_req_rsalt_q <= (v_take ? (v_req_rsalt_q ^ (v_req_ridx ? 2'd2 : 2'd1)) : v_req_rsalt_q);
      v_resp_e0 <= ((v_push & (!v_resp_widx)) ? w_51 : v_resp_e0);
      v_resp_e1 <= ((v_push & v_resp_widx) ? w_51 : v_resp_e1);
      v_resp_wsalt_q <= (v_push ? (v_resp_wsalt_q ^ (v_resp_widx ? 2'd2 : 2'd1)) : v_resp_wsalt_q);
      v_vals_fwd0_s1 <= (v_shift0 ? ((w_24 == w_18) | w_26) : v_vals_fwd0_s1);
      v_vals_wdata0_s1 <= (v_shift0 ? (w_26 ? w_22 : w_19) : v_vals_wdata0_s1);
      v_vals_fwd1_s1 <= (v_shift0 ? ((w_29 == w_18) | w_31) : v_vals_fwd1_s1);
      v_vals_wdata1_s1 <= (v_shift0 ? (w_31 ? w_22 : w_19) : v_vals_wdata1_s1);
      v_sum_s2 <= (v_shift1 ? v_sum : v_sum_s2);
      v_x_s2 <= (v_shift1 ? w_37 : v_x_s2);
      v_y_s2 <= (v_shift1 ? w_41 : v_y_s2);
      v_dif_s3 <= (v_shift2 ? v_dif : v_dif_s3);
      v_sum_s3 <= (v_shift2 ? v_sum_s2 : v_sum_s3);
      v_x_s3 <= (v_shift2 ? v_x_s2 : v_x_s3);
      v_y_s3 <= (v_shift2 ? v_y_s2 : v_y_s3);
    end
  end

  // v_vals [0:255] -- block RAM: 2 sync write ports, sync reads
  always @(posedge clk) begin
    if (w_64) v_vals[w_18] <= w_19;
    if (w_64) v_vals[w_21] <= w_22;
    if (v_vals_re0) v_vals_q0 <= v_vals[w_24];
    if (v_vals_re1) v_vals_q1 <= v_vals[w_29];
  end

endmodule

module ddl_wport_to_salt_96 (
    input          clk,
    input          rst_n,
    output [1:0]   o_wsalt,
    input  [1:0]   o_rsalt,
    output [191:0] o_data,
    output         can_receive,
    input          receive_en,
    input  [95:0]  data_write_in
);

  reg [95:0] v_o_e0;
  reg [95:0] v_o_e1;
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
      v_o_e0 <= 96'd0;
      v_o_e1 <= 96'd0;
      v_o_wsalt_q <= 2'd0;
    end else begin
      v_o_e0 <= ((v_push & (!v_o_widx)) ? data_write_in : v_o_e0);
      v_o_e1 <= ((v_push & v_o_widx) ? data_write_in : v_o_e1);
      v_o_wsalt_q <= (v_push ? (v_o_wsalt_q ^ (v_o_widx ? 2'd2 : 2'd1)) : v_o_wsalt_q);
    end
  end

endmodule

module ddl_salt_to_rport_128 (
    input          clk,
    input          rst_n,
    input  [1:0]   i_wsalt,
    output [1:0]   i_rsalt,
    input  [255:0] i_data,
    output         has_data,
    input          drop_item,
    output [127:0] data_read_out
);

  reg [1:0] v_rsalt_q;

  wire v_i_empty = i_wsalt == v_rsalt_q;
  wire v_has_item = !v_i_empty;
  wire v_i_ridx = v_rsalt_q[0] ^ v_rsalt_q[1];
  wire [127:0] v_i_item = v_i_ridx ? i_data[255:128] : i_data[127:0];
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

module rf_lvt (
    input          clk,
    input          rst_n,
    output         req_can_receive,
    input          req_receive_en,
    input  [95:0]  req_data_write_in,
    output         resp_has_data,
    input          resp_drop_item,
    output [127:0] resp_data_read_out
);

  wire [1:0] req_wsalt;
  wire [1:0] req_rsalt;
  wire [191:0] req_data;
  wire [1:0] resp_wsalt;
  wire [1:0] resp_rsalt;
  wire [255:0] resp_data;

  ddl_wport_to_salt_96 u_req_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .o_wsalt       (req_wsalt),
    .o_rsalt       (req_rsalt),
    .o_data        (req_data),
    .can_receive   (req_can_receive),
    .receive_en    (req_receive_en),
    .data_write_in (req_data_write_in)
  );

  ddl_salt_to_rport_128 u_resp_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .i_wsalt       (resp_wsalt),
    .i_rsalt       (resp_rsalt),
    .i_data        (resp_data),
    .has_data      (resp_has_data),
    .drop_item     (resp_drop_item),
    .data_read_out (resp_data_read_out)
  );

  rf_lvt_core u_rf_lvt_core (
    .clk        (clk),
    .rst_n      (rst_n),
    .req_wsalt  (req_wsalt),
    .req_rsalt  (req_rsalt),
    .req_data   (req_data),
    .resp_wsalt (resp_wsalt),
    .resp_rsalt (resp_rsalt),
    .resp_data  (resp_data)
  );

endmodule
