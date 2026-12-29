// GENERATED FILE -- DO NOT EDIT BY HAND
//
// Regenerate with: ddl build examples/bram_lookup.ddl -o examples/bram_lookup.v
//
// Verilog-2005. No `$clog2`, no width casts in expressions and no
// function calls: all three make GowinSynthesis exit with an empty log.

module bram_lookup_core (
    input         clk,
    input         rst_n,
    input  [1:0]  cmd_wsalt,
    output [1:0]  cmd_rsalt,
    input  [31:0] cmd_data,
    input  [1:0]  din_wsalt,
    output [1:0]  din_rsalt,
    input  [63:0] din_data,
    output [1:0]  resp_wsalt,
    input  [1:0]  resp_rsalt,
    output [63:0] resp_data
);

  reg [1:0] v_state;
  reg [1:0] v_cmd_rsalt_q;
  reg [1:0] v_din_rsalt_q;
  reg [31:0] v_resp_e0;
  reg [31:0] v_resp_e1;
  reg [1:0] v_resp_wsalt_q;
  reg [7:0] v_addr_r;

  reg [31:0] v_t [0:255];
  reg [31:0] v_t_q;

  wire v_cmd_empty = cmd_wsalt == v_cmd_rsalt_q;
  wire v_cmd_ridx = v_cmd_rsalt_q[0] ^ v_cmd_rsalt_q[1];
  wire [15:0] v_cmd_item = v_cmd_ridx ? cmd_data[31:16] : cmd_data[15:0];
  wire v_din_empty = din_wsalt == v_din_rsalt_q;
  wire v_din_ridx = v_din_rsalt_q[0] ^ v_din_rsalt_q[1];
  wire [31:0] v_din_item = v_din_ridx ? din_data[63:32] : din_data[31:0];
  wire v_resp_full = v_resp_wsalt_q == (~resp_rsalt);
  wire v_resp_widx = v_resp_wsalt_q[0] ^ v_resp_wsalt_q[1];
  wire v_in_s0 = v_state == 2'd0;
  wire v_in_s1 = v_state == 2'd1;
  wire v_in_s2 = v_state == 2'd2;
  wire v_in_s3 = v_state == 2'd3;
  wire v_fire_s0 = v_in_s0 & (!v_cmd_empty);
  wire v_fire_s1 = v_in_s1 & (!v_din_empty);
  wire v_fire_s3 = v_in_s3 & (!v_resp_full);
  wire [7:0] v_addr = v_cmd_item[7:0];
  wire v_branch_s0 = v_cmd_item[15];
  wire [31:0] w_60 = v_t_q;

  assign cmd_rsalt = v_cmd_rsalt_q;
  assign din_rsalt = v_din_rsalt_q;
  assign resp_wsalt = v_resp_wsalt_q;
  assign resp_data = {v_resp_e1, v_resp_e0};

  always @(posedge clk) begin
    if (!rst_n) begin
      v_state <= 2'd0;
      v_cmd_rsalt_q <= 2'd0;
      v_din_rsalt_q <= 2'd0;
      v_resp_e0 <= 32'd0;
      v_resp_e1 <= 32'd0;
      v_resp_wsalt_q <= 2'd0;
      v_addr_r <= 8'd0;
    end else begin
      v_state <= ((((v_fire_s0 | v_fire_s1) | v_in_s2) | v_fire_s3) ? (v_fire_s0 ? (v_branch_s0 ? 2'd1 : 2'd2) : (v_fire_s1 ? 2'd0 : (v_in_s2 ? 2'd3 : (v_fire_s3 ? 2'd0 : 2'd0)))) : v_state);
      v_cmd_rsalt_q <= (v_fire_s0 ? (v_cmd_rsalt_q ^ (v_cmd_ridx ? 2'd2 : 2'd1)) : v_cmd_rsalt_q);
      v_din_rsalt_q <= (v_fire_s1 ? (v_din_rsalt_q ^ (v_din_ridx ? 2'd2 : 2'd1)) : v_din_rsalt_q);
      v_resp_e0 <= ((v_fire_s3 & (!v_resp_widx)) ? w_60 : v_resp_e0);
      v_resp_e1 <= ((v_fire_s3 & v_resp_widx) ? w_60 : v_resp_e1);
      v_resp_wsalt_q <= (v_fire_s3 ? (v_resp_wsalt_q ^ (v_resp_widx ? 2'd2 : 2'd1)) : v_resp_wsalt_q);
      v_addr_r <= (v_fire_s0 ? v_addr : v_addr_r);
    end
  end

  // v_t [0:255] -- block RAM: one sync write port, sync reads
  always @(posedge clk) begin
    if (v_fire_s1) begin
      v_t[v_addr_r] <= v_din_item;
    end
    if (v_in_s2) v_t_q <= v_t[v_addr_r];
  end

endmodule

module ddl_wport_to_salt_16 (
    input         clk,
    input         rst_n,
    output [1:0]  o_wsalt,
    input  [1:0]  o_rsalt,
    output [31:0] o_data,
    output        can_receive,
    input         receive_en,
    input  [15:0] data_write_in
);

  reg [15:0] v_o_e0;
  reg [15:0] v_o_e1;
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
      v_o_e0 <= 16'd0;
      v_o_e1 <= 16'd0;
      v_o_wsalt_q <= 2'd0;
    end else begin
      v_o_e0 <= ((v_push & (!v_o_widx)) ? data_write_in : v_o_e0);
      v_o_e1 <= ((v_push & v_o_widx) ? data_write_in : v_o_e1);
      v_o_wsalt_q <= (v_push ? (v_o_wsalt_q ^ (v_o_widx ? 2'd2 : 2'd1)) : v_o_wsalt_q);
    end
  end

endmodule

module ddl_wport_to_salt_32 (
    input         clk,
    input         rst_n,
    output [1:0]  o_wsalt,
    input  [1:0]  o_rsalt,
    output [63:0] o_data,
    output        can_receive,
    input         receive_en,
    input  [31:0] data_write_in
);

  reg [31:0] v_o_e0;
  reg [31:0] v_o_e1;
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
      v_o_e0 <= 32'd0;
      v_o_e1 <= 32'd0;
      v_o_wsalt_q <= 2'd0;
    end else begin
      v_o_e0 <= ((v_push & (!v_o_widx)) ? data_write_in : v_o_e0);
      v_o_e1 <= ((v_push & v_o_widx) ? data_write_in : v_o_e1);
      v_o_wsalt_q <= (v_push ? (v_o_wsalt_q ^ (v_o_widx ? 2'd2 : 2'd1)) : v_o_wsalt_q);
    end
  end

endmodule

module ddl_salt_to_rport_32 (
    input         clk,
    input         rst_n,
    input  [1:0]  i_wsalt,
    output [1:0]  i_rsalt,
    input  [63:0] i_data,
    output        has_data,
    input         drop_item,
    output [31:0] data_read_out
);

  reg [1:0] v_rsalt_q;

  wire v_i_empty = i_wsalt == v_rsalt_q;
  wire v_has_item = !v_i_empty;
  wire v_i_ridx = v_rsalt_q[0] ^ v_rsalt_q[1];
  wire [31:0] v_i_item = v_i_ridx ? i_data[63:32] : i_data[31:0];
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

module bram_lookup (
    input         clk,
    input         rst_n,
    output        cmd_can_receive,
    input         cmd_receive_en,
    input  [15:0] cmd_data_write_in,
    output        din_can_receive,
    input         din_receive_en,
    input  [31:0] din_data_write_in,
    output        resp_has_data,
    input         resp_drop_item,
    output [31:0] resp_data_read_out
);

  wire [1:0] cmd_wsalt;
  wire [1:0] cmd_rsalt;
  wire [31:0] cmd_data;
  wire [1:0] din_wsalt;
  wire [1:0] din_rsalt;
  wire [63:0] din_data;
  wire [1:0] resp_wsalt;
  wire [1:0] resp_rsalt;
  wire [63:0] resp_data;

  ddl_wport_to_salt_16 u_cmd_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .o_wsalt       (cmd_wsalt),
    .o_rsalt       (cmd_rsalt),
    .o_data        (cmd_data),
    .can_receive   (cmd_can_receive),
    .receive_en    (cmd_receive_en),
    .data_write_in (cmd_data_write_in)
  );

  ddl_wport_to_salt_32 u_din_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .o_wsalt       (din_wsalt),
    .o_rsalt       (din_rsalt),
    .o_data        (din_data),
    .can_receive   (din_can_receive),
    .receive_en    (din_receive_en),
    .data_write_in (din_data_write_in)
  );

  ddl_salt_to_rport_32 u_resp_adapt (
    .clk           (clk),
    .rst_n         (rst_n),
    .i_wsalt       (resp_wsalt),
    .i_rsalt       (resp_rsalt),
    .i_data        (resp_data),
    .has_data      (resp_has_data),
    .drop_item     (resp_drop_item),
    .data_read_out (resp_data_read_out)
  );

  bram_lookup_core u_bram_lookup_core (
    .clk        (clk),
    .rst_n      (rst_n),
    .cmd_wsalt  (cmd_wsalt),
    .cmd_rsalt  (cmd_rsalt),
    .cmd_data   (cmd_data),
    .din_wsalt  (din_wsalt),
    .din_rsalt  (din_rsalt),
    .din_data   (din_data),
    .resp_wsalt (resp_wsalt),
    .resp_rsalt (resp_rsalt),
    .resp_data  (resp_data)
  );

endmodule
